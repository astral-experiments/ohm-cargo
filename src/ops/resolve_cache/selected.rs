//! Replays a previous feature selection when the manifests, lockfile, and source summaries match.

use crate::resolver::{PublishAgePolicy, Resolve};
use crate::util::StableHasher;
use crate::workspace::Workspace;
use cargo_util::paths;
use rustc_hash::FxHashMap as HashMap;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

use crate::resolver::{ResolveOpts, ResolveVersion};
use crate::sources::{IndexSummary, source::QueryKind};
use crate::util::data_structures::HashSet;
use crate::util::interning::InternedString;
use crate::util::{CanonicalUrl, Graph, OptVersionReq, VersionReqMatchMode};
use crate::workspace::registry::{PackageRegistry, Registry};
use crate::workspace::{Dependency, GitReference, PackageId, SourceId, Summary};

#[derive(serde::Serialize, serde::Deserialize)]
struct Selection {
    key: u64,
    packages: Vec<SelectedPackage>,
    index: crate::sources::registry::index::SelectedIndex,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct SelectedPackage {
    id: usize,
    signature: SelectedSignature,
    features: Option<Vec<InternedString>>,
    // Target lockfile package and ordinal in the parent's current dependency declarations.
    dependencies: Vec<(usize, usize)>,
}

#[derive(serde::Serialize, serde::Deserialize, PartialEq)]
enum SelectedSignature {
    Index(u64, [u8; 32]),
    Summary(u64),
}

impl SelectedSignature {
    fn for_summary(summary: &Summary, gctx: &crate::GlobalContext) -> Self {
        let id = summary.package_id();
        if id.source_id().is_registry()
            && let Some((source, digest)) = gctx
                .selected_index
                .current()
                .and_then(|i| i.lock().unwrap().observed(id))
        {
            SelectedSignature::Index(source, digest)
        } else {
            SelectedSignature::Summary(selection_summary_hash(summary))
        }
    }
}

pub(in crate::ops) struct SelectedPlan {
    path: PathBuf,
    key: u64,
    auth: [u8; 32],
}

enum Entry {
    Hit(Selection),
    Collision(Option<std::time::SystemTime>),
}

impl SelectedPlan {
    /// Even an unselected patch can change the resolver's preferred candidate.
    /// Check every registered patch against the manifest and the lockfile, then
    /// include the complete, unlocked summaries in the selection key.
    pub(in crate::ops) fn with_patches(
        fingerprint: u64,
        ws: &Workspace<'_>,
        previous: &Resolve,
        registry: &PackageRegistry<'_>,
    ) -> Option<u64> {
        if ws.gctx().may_have_config_patches() {
            return None;
        }
        let declared = ws.root_patch().ok()?;
        if declared.len() != registry.patches().len() {
            return None;
        }
        // Git source identity ignores the precise revision, and the registry
        // holds only one checkout per source. Don't depend on query order
        // to choose between conflicting entries, including unused patches.
        let mut git_sources = HashMap::default();
        let mut locked = HashSet::default();
        for id in previous
            .iter()
            .chain(previous.unused_patches().iter().copied())
            .filter(|id| id.source_id().is_git())
        {
            let source = id.source_id();
            // Registry patch matching uses Default even in prerelease mode.
            if ws.gctx().cli_unstable().prerelease
                || !Self::precise_revision(source)
                || git_sources
                    .insert(source, source)
                    .is_some_and(|other| !source.full_eq(other))
            {
                return None;
            }
            locked.insert(id);
        }
        if declared.is_empty() {
            return Some(fingerprint);
        }
        let mut inputs = Vec::new();
        for (url, declarations) in declared {
            let url = CanonicalUrl::new(&url).ok()?;
            let candidates = registry.patches().get(&url)?;
            if candidates.len() != declarations.len() {
                return None;
            }
            let mut seen = HashSet::default();
            for patch in declarations {
                let mut matched = candidates.iter().filter(|s| {
                    patch.dep.matches(s, VersionReqMatchMode::Default)
                        && patch.dep.source_id().url() == s.source_id().url()
                });
                let summary = matched.next()?;
                let id = summary.package_id();
                if matched.next().is_some()
                    || !seen.insert(id)
                    || !Self::exact_git(registry, id.source_id(), locked.get(&id)?.source_id())
                {
                    return None;
                }
                inputs.push((url.clone(), selection_summary_hash(summary)));
            }
        }
        inputs.sort_unstable();
        let mut hasher = StableHasher::new();
        (fingerprint, inputs).hash(&mut hasher);
        Some(Hasher::finish(&hasher))
    }

    fn precise_revision(source: SourceId) -> bool {
        let Some(revision) = source.precise_git_fragment() else {
            return false;
        };
        revision.len() == 40
            && revision.bytes().all(|b| b.is_ascii_hexdigit())
            && !matches!(source.git_reference(), Some(GitReference::Rev(rev))
                if rev.len() == 40 && !rev.eq_ignore_ascii_case(revision))
    }

    fn exact_git(registry: &PackageRegistry<'_>, source: SourceId, locked: SourceId) -> bool {
        source.full_eq(locked)
            && Self::precise_revision(source)
            && registry.loaded_exact_git_source(source)
    }

    fn locked_edge(
        registry: &PackageRegistry<'_>,
        declaration: &Dependency,
        target: PackageId,
        mode: VersionReqMatchMode,
    ) -> bool {
        if declaration.version_req().locked_version() != Some(target.version()) {
            return false;
        }
        if !registry.patches().is_empty() {
            let mut patches = registry.matching_patches(declaration);
            if let Some(patch) = patches.next() {
                // Registry::query short-circuits only for a unique locked patch.
                return patches.next().is_none()
                    && patch.package_id() == target
                    && patch.source_id().full_eq(target.source_id());
            }
        }
        declaration.matches_id(target, mode)
            && (!target.source_id().is_git() || declaration.source_id().full_eq(target.source_id()))
    }

    /// The workspace fingerprint includes its complete lockfile, manifests, and resolver configuration.
    /// Distinct member, feature, and dev-dependency selections can coexist in the target directory.
    pub(in crate::ops) fn new(
        ws: &Workspace<'_>,
        fingerprint: u64,
        roots: &[(Summary, ResolveOpts)],
    ) -> Option<Self> {
        if !cfg!(unix)
            || ws.gctx().may_have_config_patches()
            || !ws.root_replace().is_empty()
            || ws.resolve_publish_time().is_some()
            || ws.gctx().paths_overrides().ok()?.is_some()
            || PublishAgePolicy::new(ws.resolve_publish_time(), ws.gctx())
                .ok()?
                .is_some()
        {
            return None;
        }
        let mut hasher = StableHasher::new();
        // Resolver 1 applies some CLI flags only to the current member. Key the plan
        // by the package IDs and feature requests passed to the resolver.
        (
            4u32,
            fingerprint,
            roots,
            ws.root(),
            ws.gctx().home().as_path_unlocked(),
            ws.gctx().network_allowed(),
        )
            .hash(&mut hasher);
        let key = Hasher::finish(&hasher);
        let target = ws.target_dir();
        let auth = selection_auth_key(
            ws.gctx().home().as_path_unlocked(),
            target.as_path_unlocked(),
        )?;
        let path = target
            .as_path_unlocked()
            .join(format!(".cargo-locked-selection-v2-{:02x}", key & 63));
        Some(Self { path, key, auth })
    }

    fn read_entry(&self, path: &Path) -> Option<Entry> {
        use std::io::Read as _;
        let file = paths::open_regular(path).ok()?;
        let metadata = file.metadata().ok()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt as _;
            // SAFETY: geteuid accepts no arguments and has no memory safety requirements.
            if metadata.uid() != unsafe { libc::geteuid() } || metadata.mode() & 0o022 != 0 {
                return None;
            }
        }
        if metadata.len() > 4 << 20 {
            return None;
        }
        let mut data = Vec::with_capacity(metadata.len() as usize);
        file.take(metadata.len() + 1).read_to_end(&mut data).ok()?;
        if data.len() as u64 != metadata.len() {
            return None;
        }
        let (digest, payload) = data.split_at_checked(32)?;
        if digest != blake3::keyed_hash(&self.auth, payload).as_bytes() {
            return None;
        }
        // Selection starts with the full key. Do not decode an unrelated graph.
        if postcard::take_from_bytes::<u64>(payload).ok()?.0 != self.key {
            return Some(Entry::Collision(metadata.modified().ok()));
        }
        let selected: Selection = postcard::from_bytes(payload)
            .inspect_err(|error| {
                tracing::debug!("unable to decode a prior locked selection: {error}");
            })
            .ok()?;
        if selected.key != self.key {
            return None;
        }
        Some(Entry::Hit(selected))
    }

    /// Try a second slot only when the primary holds an authenticated
    /// selection for another key. Keep the same file limit and prefer
    /// replacing the older entry if both slots are occupied.
    fn read_selection(&mut self) -> Option<Selection> {
        let modified = match self.read_entry(&self.path)? {
            Entry::Hit(selection) => return Some(selection),
            Entry::Collision(modified) => modified,
        };
        let primary = self.key & 63;
        let other = (self.key >> 6) & 63;
        let slot = if primary == other { primary ^ 1 } else { other };
        let alternate = self
            .path
            .with_file_name(format!(".cargo-locked-selection-v2-{slot:02x}"));
        let entry = self.read_entry(&alternate);
        if matches!(entry, Some(Entry::Collision(other)) if modified <= other) {
            return None;
        }
        // Refresh this slot if the selection is absent or fails validation.
        self.path = alternate;
        match entry {
            Some(Entry::Hit(selection)) => Some(selection),
            _ => None,
        }
    }

    /// Query each locked package through its actual source. A failed query or changed
    /// index record, path summary, or checksum sends the caller through the resolver.
    pub(in crate::ops) fn load(
        &mut self,
        previous: &Resolve,
        registry: &PackageRegistry<'_>,
        roots: &[(Summary, ResolveOpts)],
        version: ResolveVersion,
        version_prefs: &crate::resolver::VersionPreferences,
        gctx: &crate::GlobalContext,
    ) -> Option<Resolve> {
        let selected = self.read_selection()?;
        let mode = if gctx.cli_unstable().prerelease {
            VersionReqMatchMode::Prerelease
        } else {
            VersionReqMatchMode::Default
        };
        let ids = previous.iter().collect::<Vec<_>>();
        let present: HashSet<_> = selected
            .packages
            .iter()
            .map(|pkg| ids.get(pkg.id).copied())
            .collect::<Option<_>>()?;
        if present.is_empty()
            || present.len() != selected.packages.len()
            || !roots
                .iter()
                .all(|(root, _)| present.contains(&root.package_id()))
            || selected
                .packages
                .iter()
                .flat_map(|pkg| &pkg.dependencies)
                .any(|(target, _)| ids.get(*target).is_none_or(|id| !present.contains(id)))
        {
            return None;
        }
        *gctx.selected_index.current()?.lock().unwrap() = selected.index;
        let roots = roots
            .iter()
            .map(|(s, _)| (s.package_id(), s))
            .collect::<HashMap<_, _>>();
        let mut graph: Graph<PackageId, HashSet<Dependency>> = Graph::new();
        let mut features = HashMap::default();
        let mut checksums = HashMap::default();
        let mut summaries = HashMap::default();
        crate::util::block_on(async {
            for pkg in selected.packages {
                let id = *ids.get(pkg.id)?;
                let summary = if let Some(summary) = roots.get(&id) {
                    (*summary).clone()
                } else {
                    let mut dep = Dependency::parse(id.name(), None, id.source_id()).ok()?;
                    dep.set_version_req(OptVersionReq::lock_to_exact(id.version()));
                    let mut matches = registry
                        .query_vec(&dep, QueryKind::Exact)
                        .await
                        .ok()?
                        .into_iter();
                    match (matches.next(), matches.next()) {
                        (Some(IndexSummary::Candidate(s)), None) if s.package_id() == id => s,
                        // The resolver permits a yanked version only when already preferred
                        // from the lockfile. This path only considers fully locked selections.
                        (Some(IndexSummary::Yanked(s)), None)
                            if s.package_id() == id && version_prefs.should_prefer(&id) =>
                        {
                            s
                        }
                        _ => {
                            tracing::debug!(
                                "the source did not return one locked candidate for {id}"
                            );
                            return None;
                        }
                    }
                };
                if (id.source_id().is_git()
                    && !Self::exact_git(registry, summary.source_id(), id.source_id()))
                    || SelectedSignature::for_summary(&summary, gctx) != pkg.signature
                {
                    tracing::debug!("the locked source summary changed for {id}");
                    return None;
                }
                let edges = graph.children_mut(id);
                for (target, ordinal) in pkg.dependencies {
                    let target = *ids.get(target)?;
                    let declaration = summary.dependencies().get(ordinal)?;
                    if !Self::locked_edge(registry, declaration, target, mode) {
                        tracing::debug!("the locked declaration changed from {id} to {target}");
                        return None;
                    }
                    edges.entry(target).or_default().insert(declaration.clone());
                }
                if let Some(f) = pkg.features {
                    features.insert(id, f);
                }
                checksums.insert(id, summary.checksum().map(str::to_owned));
                summaries.insert(id, summary);
            }
            Some(())
        })?;
        Some(Resolve::new(
            graph,
            Default::default(),
            features,
            checksums,
            Default::default(),
            Vec::new(),
            version,
            summaries,
        ))
    }

    /// Keep only successful selections whose edges all have exact versions in the lockfile.
    pub(in crate::ops) fn store(
        &self,
        previous: &Resolve,
        resolved: &Resolve,
        registry: &PackageRegistry<'_>,
        gctx: &crate::GlobalContext,
    ) -> Option<()> {
        if !resolved.replacements().is_empty() {
            return None;
        }
        let ids = previous
            .iter()
            .enumerate()
            .map(|(i, id)| (id, i))
            .collect::<HashMap<_, _>>();
        let mode = if gctx.cli_unstable().prerelease {
            VersionReqMatchMode::Prerelease
        } else {
            VersionReqMatchMode::Default
        };
        let mut features = resolved.features_clone();
        let mut packages = Vec::new();
        for id in resolved.iter() {
            let summary = resolved.summary(id);
            if id.source_id().is_git() {
                let (locked, _) = ids.get_key_value(&id)?;
                if !summary.source_id().full_eq(id.source_id())
                    || !Self::exact_git(registry, id.source_id(), locked.source_id())
                {
                    tracing::debug!("the Git source does not match the locked package {id}");
                    return None;
                }
            } else if !(id.source_id().is_path() || id.source_id().is_crates_io()) {
                return None;
            }
            let mut dependencies = Vec::new();
            for (target, declarations) in resolved.deps_not_replaced(id) {
                for decl in declarations {
                    if !Self::locked_edge(registry, decl, target, mode) {
                        tracing::debug!("unable to lock the declaration from {id} to {target}");
                        return None;
                    }
                    let ordinal = summary.dependencies().iter().position(|d| d == decl)?;
                    dependencies.push((*ids.get(&target)?, ordinal));
                }
            }
            packages.push(SelectedPackage {
                id: *ids.get(&id)?,
                signature: SelectedSignature::for_summary(summary, gctx),
                features: features.remove(&id),
                dependencies,
            });
        }
        let mut index = std::mem::take(&mut *gctx.selected_index.current()?.lock().unwrap());
        index.finish_recording();
        let data = postcard::to_allocvec(&Selection {
            key: self.key,
            packages,
            index,
        })
        .ok()?;
        if data.len() + 32 > 4 << 20 {
            return None;
        }
        use std::io::Write as _;
        let mut entry = tempfile::NamedTempFile::new_in(self.path.parent()?).ok()?;
        entry
            .write_all(blake3::keyed_hash(&self.auth, &data).as_bytes())
            .ok()?;
        entry.write_all(&data).ok()?;
        entry.persist(&self.path).ok()?;
        Some(())
    }
}

/// A restored target carries the resolver's choices. Authenticate them with a key
/// kept separately in this Cargo home's private cache.
#[cfg(unix)]
fn selection_auth_key(home: &Path, target: &Path) -> Option<[u8; 32]> {
    use std::io::{Read as _, Write as _};
    use std::os::unix::fs::MetadataExt as _;
    let directory =
        crate::workspace::parser::registry_cache::private_directory(home, ".ohm-locked-selection")?;
    if directory.starts_with(target.canonicalize().ok()?) {
        return None;
    }
    let path = directory.join("key-v2");
    if let Err(error) = path.symlink_metadata() {
        if error.kind() != std::io::ErrorKind::NotFound {
            return None;
        }
        let mut key = [0; 32];
        std::fs::File::open("/dev/urandom")
            .ok()?
            .read_exact(&mut key)
            .ok()?;
        let mut temp = tempfile::NamedTempFile::new_in(&directory).ok()?;
        temp.write_all(&key).ok()?;
        match temp.persist_noclobber(&path) {
            Ok(_) => {}
            Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(_) => return None,
        }
    }
    let mut file = paths::open_regular(&path).ok()?;
    let metadata = file.metadata().ok()?;
    // SAFETY: geteuid takes no arguments.
    if metadata.uid() != unsafe { libc::geteuid() }
        || metadata.mode() & 0o077 != 0
        || metadata.nlink() != 1
        || metadata.len() != 32
    {
        return None;
    }
    let mut key = [0; 32];
    file.read_exact(&mut key).ok()?;
    (key != [0; 32]).then_some(key)
}

#[cfg(not(unix))]
fn selection_auth_key(_: &Path, _: &Path) -> Option<[u8; 32]> {
    None
}

pub(super) fn selection_summary_hash(s: &Summary) -> u64 {
    let mut hasher = StableHasher::new();
    (
        s.package_id(),
        s.dependencies(),
        s.features(),
        s.checksum(),
        s.rust_version(),
        s.links(),
        s.pubtime(),
    )
        .hash(&mut hasher);
    // SourceId's ordinary hash deliberately ignores Git revisions and
    // canonicalizes URLs. Include the exact source for every declaration.
    for source in std::iter::once(s.source_id())
        .chain(s.dependencies().iter().map(Dependency::source_id))
        .filter(|source| source.is_git())
    {
        (source.url().as_str(), source.precise_git_fragment()).hash(&mut hasher);
    }
    Hasher::finish(&hasher)
}
