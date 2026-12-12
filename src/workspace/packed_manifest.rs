//! Compact, private representation of the build information in a published manifest.
use super::*;
use crate::workspace::summary::PackedIndexSummary;
use serde::Deserialize;

// The public Target serialization used by cargo metadata is deliberately lossy.
#[derive(Serialize, Deserialize)]
#[serde(remote = "TargetKind")]
pub(super) enum Kind {
    Lib(#[serde(deserialize_with = "crate_types")] Vec<CrateType>),
    Bin,
    Test,
    Bench,
    ExampleLib(#[serde(deserialize_with = "crate_types")] Vec<CrateType>),
    ExampleBin,
    CustomBuild,
}

fn crate_types<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<CrateType>, D::Error> {
    Ok(Vec::<String>::deserialize(d)?
        .iter()
        .map(|name| {
            if name == "proc-macro" {
                CrateType::ProcMacro
            } else {
                CrateType::from(name)
            }
        })
        .collect())
}

#[derive(Serialize, Deserialize)]
struct Published {
    summary: PackedIndexSummary,
    targets: Vec<Arc<TargetInner>>,
    metadata: ManifestMetadata,
    exclude: Vec<String>,
    include: Vec<String>,
    publish: Option<Vec<String>>,
    edition: Edition,
    default_run: Option<String>,
    resolve_behavior: Option<ResolveBehavior>,
    lint_rustflags: Arc<Vec<String>>,
    has_metadata: bool,
}

impl Manifest {
    pub(crate) fn pack_published(&self, gctx: &GlobalContext) -> Option<Vec<u8>> {
        if !self.warnings.0.is_empty()
            || !matches!(self.workspace, WorkspaceConfig::Member { root: None })
            || self.document.is_some()
            || self.embedded
            || self.default_kind.is_some()
            || self.forced_kind.is_some()
            || self.im_a_teapot.is_some()
            || self.metabuild.is_some()
            || self.hints.is_some()
            || !self.replace.is_empty()
            || !self.patch.is_empty()
            || self.links != self.metadata.links
            || self.rust_version != self.metadata.rust_version
            || self.targets.iter().any(|t| {
                t.inner
                    .kind
                    .crate_types()
                    .iter()
                    .any(|ty| matches!(ty, CrateType::Other(_)))
            })
            || !crate::workspace::parser::published::eligible(
                self.original_toml()?,
                self.normalized_toml(),
            )
        {
            return None;
        }
        let deps = SourceId::crates_io(gctx).ok()?;
        let packed = Published {
            summary: PackedIndexSummary::pack_dependencies(&self.summary, deps)?,
            targets: self.targets.iter().map(|t| t.inner.clone()).collect(),
            metadata: self.metadata.clone(),
            exclude: self.exclude.clone(),
            include: self.include.clone(),
            publish: self.publish.clone(),
            edition: self.edition,
            default_run: self.default_run.clone(),
            resolve_behavior: self.resolve_behavior,
            lint_rustflags: self.lint_rustflags.clone(),
            has_metadata: self.custom_metadata.is_some(),
        };
        postcard::to_allocvec(&(0xffu8, packed)).ok()
    }

    pub(crate) fn unpack_published(
        payload: &[u8],
        contents: &mut String,
        source: SourceId,
        gctx: &GlobalContext,
    ) -> Option<Self> {
        let (data, rest) =
            postcard::take_from_bytes::<Published>(payload.strip_prefix(&[0xff])?).ok()?;
        if !rest.is_empty() {
            return None;
        }
        let deps = SourceId::crates_io(gctx).ok()?;
        let summary = data.summary.unpack_dependencies(source, deps)?;
        let unstable_features = Features::new(&[], gctx, &mut Vec::new(), false).ok()?;
        tracing::trace!(
            "reusing published registry manifest for {}",
            summary.package_id()
        );
        Some(Self {
            contents: Some(Rc::new(std::mem::take(contents))),
            document: None,
            tomls: Tomls::Published {
                views: Default::default(),
                has_metadata: data.has_metadata,
            },
            summary,
            targets: data
                .targets
                .into_iter()
                .map(|inner| Target { inner })
                .collect(),
            default_kind: None,
            forced_kind: None,
            links: data.metadata.links.clone(),
            warnings: Warnings::new(),
            exclude: data.exclude,
            include: data.include,
            rust_version: data.metadata.rust_version.clone(),
            metadata: data.metadata,
            custom_metadata: None,
            publish: data.publish,
            replace: Vec::new(),
            patch: Default::default(),
            workspace: WorkspaceConfig::Member { root: None },
            unstable_features,
            edition: data.edition,
            im_a_teapot: None,
            default_run: data.default_run,
            metabuild: None,
            resolve_behavior: data.resolve_behavior,
            lint_rustflags: data.lint_rustflags,
            hints: None,
            embedded: false,
        })
    }
}
