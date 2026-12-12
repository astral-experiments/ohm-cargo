//! Read manifest source from a content-keyed representation on subsequent runs.

use std::cell::Cell;
use std::collections::BTreeSet;
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::SystemTime;

use cargo_util_schemas::manifest::{
    InheritableDependency, PackageName, TomlInheritedDependency, TomlManifest,
};
use serde::Deserialize;

use crate::util::GlobalContext;

const MAGIC: &[u8] = b"ohm-registry-json-v2\0";
const DIRECTORY: &str = ".ohm-registry-json-v2";
const MAX_SOURCE: usize = 256 * 1024;
const MAX_ENTRY: usize = 64 * 1024;
const MAX_DEPTH: usize = 32;

// The lockfile pins the TOML and JSON codecs that wrote the entry.
static PARSER: LazyLock<blake3::Hash> = LazyLock::new(|| {
    let mut hash = blake3::Hasher::new();
    hash.update(MAGIC);
    hash.update(b"bare-inheritance-v1");
    hash.update(include_bytes!("../../../Cargo.lock"));
    hash.update(env!("CARGO_PKG_VERSION").as_bytes());
    hash.update(option_env!("CARGO_COMMIT_HASH").unwrap_or("").as_bytes());
    hash.finalize()
});

pub(crate) fn directory(home: &Path) -> Option<PathBuf> {
    private_directory(home, DIRECTORY)
}

pub(crate) fn private_directory(home: &Path, name: &str) -> Option<PathBuf> {
    let home = home.canonicalize().ok()?;
    if !trusted_ancestors(&home) {
        return None;
    }
    let directory = home.join(name);
    let _ = fs::DirBuilder::new().mode(0o700).create(&directory);
    let meta = directory.symlink_metadata().ok()?;
    (meta.is_dir() && private(&meta)).then_some(directory)
}

fn private(meta: &fs::Metadata) -> bool {
    // SAFETY: geteuid has no arguments or memory-safety requirements.
    meta.uid() == unsafe { libc::geteuid() } && meta.mode() & 0o077 == 0
}

fn trusted_ancestors(dir: &Path) -> bool {
    // SAFETY: geteuid has no arguments or memory-safety requirements.
    let uid = unsafe { libc::geteuid() };
    dir.ancestors().all(|p| {
        let Ok(meta) = p.symlink_metadata() else {
            return false;
        };
        meta.is_dir()
            && (meta.uid() == uid || meta.uid() == 0)
            && (meta.mode() & 0o022 == 0 || (meta.uid() == 0 && meta.mode() & 0o1000 != 0))
    })
}

/// Cache the end of the resolution-relevant prefix of a workspace root
/// manifest. The caller derives it from the TOML parser's spans. Keep these
/// records separate from manifest JSON while sharing the same bounded slots,
/// permissions, integrity checks, and atomic writes.
pub(crate) fn root_resolution_inputs<'s>(
    gctx: &GlobalContext,
    contents: &'s str,
    parse: impl FnOnce() -> Option<&'s str>,
) -> &'s str {
    let Some(entry) = Entry::for_resolution(gctx, contents) else {
        return parse().unwrap_or(contents);
    };
    if let Some(prefix) = entry.read_payload(|payload| {
        let end = u32::from_le_bytes(payload.try_into().ok()?);
        contents.get(..end as usize)
    }) {
        return prefix;
    }
    let Some(prefix) = parse() else {
        return contents;
    };
    // Entry::for_resolution bounds the source length to MAX_SOURCE.
    let _ = entry.write_payload(&(prefix.len() as u32).to_le_bytes());
    prefix
}

/// Reuse the styled report only after the caller has evaluated the lint.
/// Include the diagnostic's version, displayed path, normalized inputs and
/// renderer settings. Frame fields so that concatenations cannot alias.
pub(crate) fn manifest_report(
    gctx: &GlobalContext,
    contents: &str,
    fields: &[&str],
    width: usize,
    unicode: bool,
    render: impl FnOnce() -> String,
) -> String {
    if !gctx.cli_unstable().ohm_defaults() || contents.len() > MAX_SOURCE {
        return render();
    }
    let Some(directory) = gctx.registry_manifest_cache() else {
        return render();
    };
    let domain = blake3::keyed_hash(PARSER.as_bytes(), b"manifest-report-v1");
    let mut key = blake3::Hasher::new_keyed(domain.as_bytes());
    key.update(&(width as u64).to_le_bytes());
    key.update(&[u8::from(unicode)]);
    for field in fields.iter().copied().chain([contents]) {
        key.update(&(field.len() as u64).to_le_bytes());
        key.update(field.as_bytes());
    }
    let entry = Entry::with_key(directory, key.finalize());
    if let Some(report) =
        entry.read_payload(|bytes| std::str::from_utf8(bytes).ok().map(str::to_owned))
    {
        return report;
    }
    let report = render();
    let _ = entry.write_payload(report.as_bytes());
    report
}

pub(super) struct Entry<'a> {
    directory: &'a Path,
    path: PathBuf,
    alternate: PathBuf,
    key: blake3::Hash,
    store_in_alternate: Cell<Option<bool>>,
}

impl<'a> Entry<'a> {
    pub(super) fn new(gctx: &'a GlobalContext, contents: &str) -> Option<Self> {
        if contents.len() > MAX_SOURCE {
            return None;
        }
        Some(Self::at(gctx.registry_manifest_cache()?, contents))
    }

    fn at(directory: &'a Path, contents: &str) -> Self {
        Self::with_key(
            directory,
            blake3::keyed_hash(PARSER.as_bytes(), contents.as_bytes()),
        )
    }

    fn for_resolution(gctx: &'a GlobalContext, contents: &str) -> Option<Self> {
        if !gctx.cli_unstable().ohm_defaults() || contents.len() > MAX_SOURCE {
            return None;
        }
        let directory = gctx.registry_manifest_cache()?;
        // Bump this tag if the rules for omitting trailing tables change.
        let domain = blake3::keyed_hash(PARSER.as_bytes(), b"workspace-resolution-prefix-v1");
        let key = blake3::keyed_hash(domain.as_bytes(), contents.as_bytes());
        Some(Self::with_key(directory, key))
    }

    fn with_key(directory: &'a Path, key: blake3::Hash) -> Self {
        // Both choices use the same 4,096 slots, bounding committed records to 256 MiB.
        let slot = u16::from_be_bytes([key.as_bytes()[0], key.as_bytes()[1]]) >> 4;
        let alternate = u16::from_be_bytes([key.as_bytes()[1], key.as_bytes()[2]]) & 0x0fff;
        Self {
            directory,
            path: directory.join(format!("{slot:03x}")),
            alternate: directory.join(format!("{alternate:03x}")),
            key,
            store_in_alternate: Cell::new(None),
        }
    }

    /// Packed records contain absolute target paths. Bind them to the precise
    /// manifest location as well as its contents and the parser version.
    pub(super) fn registry(gctx: &'a GlobalContext, path: &Path, contents: &str) -> Option<Self> {
        if contents.len() > MAX_SOURCE {
            return None;
        }
        let directory = gctx.registry_manifest_cache()?;
        let mut key = blake3::Hasher::new_keyed(PARSER.as_bytes());
        key.update(b"published-manifest-v2\0");
        key.update(path.as_os_str().as_encoded_bytes());
        key.update(&[0]);
        key.update(contents.as_bytes());
        Some(Self::with_key(directory, key.finalize()))
    }

    pub(super) fn read_registry(
        &self,
        path: &Path,
        source: super::SourceId,
        gctx: &GlobalContext,
        mut contents: String,
    ) -> super::CargoResult<super::EitherManifest> {
        use super::{EitherManifest, Manifest, prepare_manifest};
        if let Some(result) = self.read_payload(|bytes| {
            if bytes.first() == Some(&0xff) {
                let manifest = Manifest::unpack_published(bytes, &mut contents, source, gctx)?;
                return Some(Ok(EitherManifest::Real(manifest)));
            }
            let original = Self::decode(bytes)?;
            Some(prepare_manifest(
                path,
                source,
                gctx,
                false,
                std::mem::take(&mut contents),
                original,
            ))
        }) {
            return result;
        }
        // Keep the spanned document for the ordinary cache if the package
        // needs discovery, inheritance, or other inputs besides its source.
        let doc = super::parse_document(&contents)
            .map_err(|e| super::emit_toml_diagnostic(e.into(), &contents, path, gctx))?;
        let original = super::deserialize_toml(toml::de::Deserializer::from(doc.clone())).map_err(
            |mut e| {
                e.set_input(Some(&contents));
                super::emit_toml_diagnostic(e.into(), &contents, path, gctx)
            },
        )?;
        let unused = original._unused_keys.clone();
        let manifest = prepare_manifest(path, source, gctx, false, contents.clone(), original)?;
        if let EitherManifest::Real(real) = &manifest
            && let Some(bytes) = real.pack_published(gctx)
            && self.write_payload(&bytes).is_some()
        {
            return Ok(manifest);
        }
        self.store(doc, &unused);
        Ok(manifest)
    }

    pub(super) fn read(&self) -> Option<TomlManifest> {
        self.read_payload(Self::decode)
    }
    fn decode(payload: &[u8]) -> Option<TomlManifest> {
        let (mut manifest, unused_keys, inherited): (
            TomlManifest,
            BTreeSet<String>,
            Vec<PackageName>,
        ) = serde_json::from_slice(payload).ok()?;
        if !inherited.is_empty() {
            let deps = manifest.dependencies.as_mut()?;
            for name in inherited {
                let value = InheritableDependency::Inherit(TomlInheritedDependency {
                    workspace: true,
                    features: None,
                    optional: None,
                    public: None,
                    default_features: None,
                    default_features2: None,
                    _unused_keys: Default::default(),
                });
                if deps.insert(name, value).is_some() {
                    return None;
                }
            }
        }
        manifest._unused_keys = unused_keys;
        Some(manifest)
    }

    fn read_payload<T>(&self, decode: impl FnOnce(&[u8]) -> Option<T>) -> Option<T> {
        let bytes = self.probe()?;
        decode(self.verified_payload(&bytes)?)
    }

    /// If both slots belong to other keys, replace the older record. Always
    /// overwriting the alternate lets two frequent keys evict each other
    /// indefinitely while stale records occupy their primary slots.
    fn probe(&self) -> Option<Vec<u8>> {
        self.store_in_alternate.set(Some(false));
        let (primary, modified) = Self::read_bytes(&self.path)?;
        if self.path == self.alternate || !self.collides(&primary) {
            return Some(primary);
        }
        self.store_in_alternate.set(Some(true));
        let (alternate, other) = Self::read_bytes(&self.alternate)?;
        if self.collides(&alternate) {
            self.store_in_alternate.set(Some(other < modified));
            return None;
        }
        Some(alternate)
    }

    fn read_bytes(path: &Path) -> Option<(Vec<u8>, Option<SystemTime>)> {
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)
            .ok()?;
        let meta = file.metadata().ok()?;
        if !meta.is_file() || !private(&meta) || meta.len() > MAX_ENTRY as u64 {
            return None;
        }
        let mut bytes = Vec::with_capacity(meta.len() as usize);
        file.take(meta.len() + 1).read_to_end(&mut bytes).ok()?;
        if bytes.len() as u64 != meta.len() {
            return None;
        }
        Some((bytes, meta.modified().ok()))
    }

    fn collides(&self, bytes: &[u8]) -> bool {
        bytes
            .strip_prefix(MAGIC)
            .and_then(|body| body.get(..32))
            .is_some_and(|key| key != self.key.as_bytes())
    }

    fn verified_payload<'b>(&self, bytes: &'b [u8]) -> Option<&'b [u8]> {
        let body = bytes
            .strip_prefix(MAGIC)?
            .strip_prefix(self.key.as_bytes().as_slice())?;
        let (digest, payload) = body.split_at_checked(32)?;
        if digest != blake3::keyed_hash(self.key.as_bytes(), payload).as_bytes() {
            return None;
        }
        Some(payload)
    }

    pub(super) fn store(
        &self,
        document: toml::Spanned<toml::de::DeTable<'_>>,
        unused_keys: &BTreeSet<String>,
    ) {
        let _ = self.try_store(document, unused_keys);
    }

    fn try_store(
        &self,
        document: toml::Spanned<toml::de::DeTable<'_>>,
        unused_keys: &BTreeSet<String>,
    ) -> Option<()> {
        let mut value = toml::Value::deserialize(toml::de::Deserializer::from(document)).ok()?;
        if !supported(&value, 0) {
            return None;
        }
        // Encode bare inheritance as a list. Keep all other declarations on
        // the schema path, including tables with any unrecognized keys.
        let mut inherited = Vec::new();
        if let Some(table) = value
            .get_mut("dependencies")
            .and_then(toml::Value::as_table_mut)
        {
            table.retain(|name, v| {
                if let Some(entry) = v.as_table()
                    && entry.len() == 1
                    && entry.get("workspace").and_then(toml::Value::as_bool) == Some(true)
                {
                    inherited.push(name.to_owned());
                    false
                } else {
                    true
                }
            });
        }
        let payload = serde_json::to_vec(&(&value, unused_keys, inherited)).ok()?;
        self.write_payload(&payload)
    }

    fn write_payload(&self, payload: &[u8]) -> Option<()> {
        if MAGIC.len() + 64 + payload.len() > MAX_ENTRY {
            return None;
        }
        if !trusted_ancestors(self.directory) || !private(&self.directory.symlink_metadata().ok()?)
        {
            return None;
        }
        // The normal read-then-store path reuses its placement decision. A racing
        // writer can only cause another cache miss; every read checks the full key.
        if self.store_in_alternate.get().is_none() {
            let _ = self.probe();
        }
        let path = if self.store_in_alternate.get() == Some(true) {
            &self.alternate
        } else {
            &self.path
        };
        match path.symlink_metadata() {
            Ok(meta) if !meta.is_file() || !private(&meta) => return None,
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return None,
            _ => {}
        }
        let mut temporary = tempfile::NamedTempFile::new_in(self.directory).ok()?;
        temporary.write_all(MAGIC).ok()?;
        temporary.write_all(self.key.as_bytes()).ok()?;
        temporary
            .write_all(blake3::keyed_hash(self.key.as_bytes(), payload).as_bytes())
            .ok()?;
        temporary.write_all(payload).ok()?;
        temporary.persist(path).ok()?;
        Some(())
    }
}

fn supported(value: &toml::Value, depth: usize) -> bool {
    if depth > MAX_DEPTH {
        return false;
    }
    match value {
        toml::Value::Float(_) | toml::Value::Datetime(_) => false,
        toml::Value::Array(items) => items.iter().all(|v| supported(v, depth + 1)),
        toml::Value::Table(items) => items
            .iter()
            .all(|(k, v)| k != "$__toml_private_datetime" && supported(v, depth + 1)),
        _ => true,
    }
}

/// Creates a private Cargo home for tests that exercise cache hits.
#[cfg(test)]
pub(crate) fn private_home() -> tempfile::TempDir {
    use std::os::unix::fs::PermissionsExt as _;

    let mut builder = tempfile::Builder::new();
    builder.permissions(fs::Permissions::from_mode(0o700));
    crate::util::test_temp_parents()
        .filter(|parent| parent.to_str().is_some() && trusted_ancestors(parent))
        .find_map(|parent| builder.tempdir_in(parent).ok())
        .expect("private-cache tests need a writable temporary directory with trusted ancestors")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::parser::deserialize_toml;
    use std::os::unix::fs::{PermissionsExt, symlink};

    const SOURCE: &str = r#"
[package]
name = "example"
version = "1.0.0"
unknown = "keep this warning"
[package.metadata]
signed = [-9223372036854775808, 9223372036854775807]
nested = [{ text = "a\tb", flag = true }]
[dependencies.other]
version = "1"
default-features = false
unknown-option = "keep this dependency warning"
[lib]
path = "src/lib.rs"
"#;

    const INVALID_PAYLOADS: &[&[u8]] = &[
        b"{",
        b"{}",
        b"[{}, []] null",
        br#"[{"package":{"name":17}}, []]"#,
        b"[{}, [17]]",
    ];

    impl Entry<'_> {
        fn store_source(&self, contents: &str) -> Option<()> {
            let document = toml::de::DeTable::parse(contents).unwrap();
            let manifest = deserialize_toml(toml::de::Deserializer::from(document.clone())).ok()?;
            self.try_store(document, &manifest._unused_keys)
        }
    }

    #[test]
    fn typed_fields_metadata_and_ignored_keys_round_trip() {
        let home = private_home();
        let dir = directory(home.path()).unwrap();
        let entry = Entry::at(&dir, SOURCE);
        let expected = deserialize_toml(toml::de::Deserializer::parse(SOURCE).unwrap()).unwrap();
        assert!(expected._unused_keys.contains("package.unknown"));
        let dependency = expected
            .dependencies
            .as_ref()
            .unwrap()
            .values()
            .next()
            .unwrap();
        assert_eq!(dependency.unused_keys(), ["unknown-option"]);
        assert!(entry.read().is_none());
        entry.store_source(SOURCE).unwrap();
        assert_eq!(
            format!("{:?}", entry.read().unwrap()),
            format!("{expected:?}")
        );
    }

    #[test]
    fn cached_bare_inheritance_preserves_dependency_options() {
        let home = private_home();
        let dir = directory(home.path()).unwrap();
        let bare = "[dependencies]\nfirst.workspace = true\nlast = { workspace = true }\n";
        let mixed = format!(
            r#"{bare}alias = {{ package = "renamed", version = "1" }}
[dependencies.middle]
workspace = true
optional = true
features = ["read"]
default-features = false
unknown-option = "keep this warning"
"#
        );
        for source in [bare, mixed.as_str()] {
            let entry = Entry::at(&dir, source);
            entry.store_source(source).unwrap();
            assert_manifest(&entry, source);
        }
    }

    #[test]
    fn collisions_corruption_and_invalid_payloads_are_misses() {
        let home = private_home();
        let dir = directory(home.path()).unwrap();
        let entry = Entry::at(&dir, SOURCE);
        entry.store_source(SOURCE).unwrap();
        let bytes = fs::read(&entry.path).unwrap();
        let mut other = Entry::at(&dir, "[package]\nname = 'other'\nversion = '2'\n");
        other.path = entry.path.clone();
        assert!(other.read().is_none());
        for offset in [0, MAGIC.len(), MAGIC.len() + 32, bytes.len() - 1] {
            let mut corrupt = bytes.clone();
            corrupt[offset] ^= 1;
            fs::write(&entry.path, corrupt).unwrap();
            assert!(entry.read().is_none());
        }
        for &payload in INVALID_PAYLOADS {
            let mut bad = bytes[..MAGIC.len() + 32].to_vec();
            bad.extend_from_slice(blake3::keyed_hash(entry.key.as_bytes(), payload).as_bytes());
            bad.extend_from_slice(payload);
            fs::write(&entry.path, bad).unwrap();
            assert!(entry.read().is_none());
        }
        fs::write(&entry.path, vec![0; MAX_ENTRY + 1]).unwrap();
        assert!(entry.read().is_none());
    }

    #[test]
    fn unsupported_toml_is_left_to_the_original_reader() {
        let home = private_home();
        let dir = directory(home.path()).unwrap();
        for field in [
            "x = nan",
            "x = -0.0",
            "x = 2026-10-25T00:00:00Z",
            "x = [{ y = 1.5 }]",
            "'$__toml_private_datetime' = '2000-01-01'",
        ] {
            let source = format!("[package]\nname='p'\nversion='1'\n[package.metadata]\n{field}\n");
            let entry = Entry::at(&dir, &source);
            assert!(entry.store_source(&source).is_none());
            assert!(!entry.path.exists(), "{field}");
        }
        assert!(!supported(&toml::Value::String("x".into()), MAX_DEPTH + 1));
    }

    #[test]
    fn cache_paths_must_be_private_regular_files() {
        let home = private_home();
        let dir = directory(home.path()).unwrap();
        let entry = Entry::at(&dir, SOURCE);
        entry.store_source(SOURCE).unwrap();
        fs::set_permissions(&entry.path, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(entry.read().is_none());
        let external = home.path().join("sentinel");
        fs::write(&external, b"untouched").unwrap();
        fs::remove_file(&entry.path).unwrap();
        symlink(&external, &entry.path).unwrap();
        assert!(entry.store_source(SOURCE).is_none());
        assert!(entry.read().is_none());
        assert_eq!(fs::read(&external).unwrap(), b"untouched");
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(directory(home.path()).is_none());
    }

    fn at_slots<'a>(cache: &'a Path, contents: &str, first: &str, second: &str) -> Entry<'a> {
        let mut entry = Entry::at(cache, contents);
        entry.path = cache.join(first);
        entry.alternate = cache.join(second);
        entry
    }

    fn assert_manifest(entry: &Entry<'_>, contents: &str) {
        let expected = deserialize_toml(toml::de::Deserializer::parse(contents).unwrap()).unwrap();
        assert_eq!(
            format!("{expected:?}"),
            format!("{:?}", entry.read().unwrap())
        );
    }

    #[test]
    fn choices_use_adjacent_twelve_bit_fields() {
        let home = private_home();
        let cache = directory(home.path()).unwrap();
        for suffix in ["", "# a", "# b", "# c"] {
            let entry = Entry::at(&cache, &format!("{SOURCE}\n{suffix}"));
            let key = entry.key.to_hex();
            assert_eq!(entry.path.file_name().unwrap(), &key.as_str()[..3]);
            assert_eq!(entry.alternate.file_name().unwrap(), &key.as_str()[3..6]);
        }
    }

    #[test]
    fn primary_collision_keeps_both_entries() {
        let home = private_home();
        let cache = directory(home.path()).unwrap();
        let other = SOURCE.replace("example", "second-fixture");
        let first = at_slots(&cache, SOURCE, "001", "002");
        let second = at_slots(&cache, &other, "001", "003");
        assert!(first.read().is_none());
        first.store_source(SOURCE).unwrap();
        let original = fs::read(&first.path).unwrap();
        assert!(second.read().is_none());
        assert_eq!(second.store_in_alternate.get(), Some(true));
        second.store_source(&other).unwrap();
        assert_eq!(fs::read(&first.path).unwrap(), original);
        assert_manifest(&first, SOURCE);
        assert_manifest(&second, &other);
        assert_eq!(fs::read_dir(&cache).unwrap().count(), 2);
    }

    #[test]
    fn full_choices_replace_the_older_record() {
        use std::time::{Duration, UNIX_EPOCH};

        let second_source = SOURCE.replace("example", "second-fixture");
        let third_source = SOURCE.replace("example", "third-fixture");
        // Equal timestamps select the primary, like the locked selection cache.
        for (a, b) in [(10, 20), (20, 10), (20, 20)] {
            let home = private_home();
            let cache = directory(home.path()).unwrap();
            let first = at_slots(&cache, SOURCE, "001", "002");
            let second = at_slots(&cache, &second_source, "003", "004");
            let third = at_slots(&cache, &third_source, "001", "003");
            first.store_source(SOURCE).unwrap();
            second.store_source(&second_source).unwrap();
            for (path, seconds) in [(&first.path, a), (&second.path, b)] {
                OpenOptions::new()
                    .write(true)
                    .open(path)
                    .unwrap()
                    .set_modified(UNIX_EPOCH + Duration::from_secs(seconds))
                    .unwrap();
            }
            let (kept, source, evicted) = if a <= b {
                (&second, second_source.as_str(), &first)
            } else {
                (&first, SOURCE, &second)
            };
            let before = fs::read(&kept.path).unwrap();
            assert!(third.read().is_none());
            third.store_source(&third_source).unwrap();
            assert_eq!(fs::read(&kept.path).unwrap(), before);
            assert_manifest(kept, source);
            assert_manifest(&third, &third_source);
            assert!(evicted.read().is_none());
            assert_eq!(fs::read_dir(&cache).unwrap().count(), 2);
        }
    }

    #[test]
    fn matching_primary_does_not_consult_the_alternate() {
        let home = private_home();
        let cache = directory(home.path()).unwrap();
        let entry = at_slots(&cache, SOURCE, "001", "002");
        entry.store_source(SOURCE).unwrap();
        symlink(home.path().join("missing"), &entry.alternate).unwrap();
        assert_manifest(&entry, SOURCE);
        assert_eq!(entry.store_in_alternate.get(), Some(false));
    }

    #[test]
    fn equal_choices_use_one_slot() {
        let home = private_home();
        let cache = directory(home.path()).unwrap();
        let other = SOURCE.replace("example", "second-fixture");
        let first = at_slots(&cache, SOURCE, "001", "001");
        let second = at_slots(&cache, &other, "001", "001");
        first.store_source(SOURCE).unwrap();
        assert!(second.read().is_none());
        assert_eq!(second.store_in_alternate.get(), Some(false));
        second.store_source(&other).unwrap();
        assert!(first.read().is_none());
        assert_manifest(&second, &other);
        assert_eq!(fs::read_dir(&cache).unwrap().count(), 1);
    }

    #[test]
    fn alternate_checks_full_key_digest_and_complete_payload() {
        let home = private_home();
        let cache = directory(home.path()).unwrap();
        let other = SOURCE.replace("example", "second-fixture");
        let first = at_slots(&cache, SOURCE, "001", "002");
        let second = at_slots(&cache, &other, "001", "003");
        first.store_source(SOURCE).unwrap();
        assert!(second.read().is_none());
        second.store_source(&other).unwrap();
        let original = fs::read(&second.alternate).unwrap();
        for offset in [0, MAGIC.len(), MAGIC.len() + 32, original.len() - 1] {
            let mut bytes = original.clone();
            bytes[offset] ^= 1;
            fs::write(&second.alternate, bytes).unwrap();
            assert!(second.read().is_none());
        }
        for &payload in INVALID_PAYLOADS {
            let mut bytes = original[..MAGIC.len() + 32].to_vec();
            bytes.extend_from_slice(blake3::keyed_hash(second.key.as_bytes(), payload).as_bytes());
            bytes.extend_from_slice(payload);
            fs::write(&second.alternate, bytes).unwrap();
            assert!(second.read().is_none());
        }
        fs::write(&second.alternate, vec![0; MAX_ENTRY + 1]).unwrap();
        assert!(second.read().is_none());
        assert_manifest(&first, SOURCE);
    }

    #[test]
    fn alternate_refuses_public_files_symlinks_and_fifos() {
        use std::ffi::CString;
        use std::os::unix::fs::FileTypeExt;

        let home = private_home();
        let cache = directory(home.path()).unwrap();
        let other = SOURCE.replace("example", "second-fixture");
        let first = at_slots(&cache, SOURCE, "001", "002");
        let second = at_slots(&cache, &other, "001", "003");
        first.store_source(SOURCE).unwrap();
        assert!(second.read().is_none());
        second.store_source(&other).unwrap();
        fs::set_permissions(&second.alternate, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(second.read().is_none());
        assert!(second.store_source(&other).is_none());
        fs::remove_file(&second.alternate).unwrap();
        let outside = home.path().join("outside");
        fs::write(&outside, b"sentinel").unwrap();
        symlink(&outside, &second.alternate).unwrap();
        assert!(second.read().is_none());
        assert!(second.store_source(&other).is_none());
        assert_eq!(fs::read(&outside).unwrap(), b"sentinel");
        fs::remove_file(&second.alternate).unwrap();
        let name = CString::new(second.alternate.as_os_str().as_encoded_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        assert!(second.read().is_none());
        assert!(second.store_source(&other).is_none());
        assert!(
            second
                .alternate
                .symlink_metadata()
                .unwrap()
                .file_type()
                .is_fifo()
        );
        assert_manifest(&first, SOURCE);
    }

    #[test]
    fn missing_primary_is_filled_even_if_the_alternate_matches() {
        let home = private_home();
        let cache = directory(home.path()).unwrap();
        let existing = at_slots(&cache, SOURCE, "002", "003");
        let entry = at_slots(&cache, SOURCE, "001", "002");
        existing.store_source(SOURCE).unwrap();
        assert!(entry.read().is_none());
        assert_eq!(entry.store_in_alternate.get(), Some(false));
        entry.store_source(SOURCE).unwrap();
        assert_manifest(&entry, SOURCE);
        assert_manifest(&existing, SOURCE);
        assert_eq!(fs::read_dir(&cache).unwrap().count(), 2);
    }

    fn registry_context(home: &Path) -> GlobalContext {
        let mut gctx = GlobalContext::new(
            cargo_util_terminal::Shell::new(),
            home.to_path_buf(),
            home.to_path_buf(),
        );
        gctx.nightly_features_allowed = true;
        gctx.configure(
            0,
            false,
            None,
            false,
            false,
            true,
            &None,
            &["ohm-defaults=yes".into()],
            &[],
        )
        .unwrap();
        assert!(gctx.registry_manifest_cache().is_some());
        gctx
    }

    #[test]
    fn manifest_reports_require_identical_source_fields_and_renderer() {
        let home = private_home();
        let gctx = registry_context(home.path());
        let fields = ["lint-v1", "a", "bc", "warn"];
        let read = |source: &str, args: &[&str], width, unicode| {
            manifest_report(&gctx, source, args, width, unicode, || "miss".to_owned())
        };
        let original = "\x1b[33mwarning\x1b[0m: π";
        let _ = manifest_report(&gctx, SOURCE, &fields, 80, false, || original.to_owned());
        assert_eq!(read(SOURCE, &fields, 80, false), original);
        assert_eq!(read(SOURCE, &fields, 100, false), "miss");
        assert_eq!(read(SOURCE, &fields, 80, true), "miss");
        assert_eq!(read(&format!("\n{SOURCE}"), &fields, 80, false), "miss");
        for changed in [
            ["lint-v2", "a", "bc", "warn"],
            ["lint-v1", "ab", "c", "warn"],
            ["lint-v1", "a", "bc", "deny"],
        ] {
            assert_eq!(read(SOURCE, &changed, 80, false), "miss");
        }
        // A report is neither a parsed manifest nor a workspace prefix.
        assert!(Entry::new(&gctx, SOURCE).unwrap().read().is_none());
        assert!(
            Entry::for_resolution(&gctx, SOURCE)
                .unwrap()
                .read_payload(|_| Some(()))
                .is_none()
        );
    }

    #[test]
    fn damaged_report_is_regenerated() {
        let home = private_home();
        let gctx = registry_context(home.path());
        let report =
            |text: &str| manifest_report(&gctx, SOURCE, &["lint"], 80, false, || text.to_owned());
        assert_eq!(report("initial"), "initial");
        let directory = gctx.registry_manifest_cache().unwrap();
        let path = fs::read_dir(directory)
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let mut bytes = fs::read(&path).unwrap();
        *bytes.last_mut().unwrap() ^= 1;
        fs::write(path, bytes).unwrap();
        assert_eq!(report("repaired"), "repaired");
        assert_eq!(report("unexpected miss"), "repaired");
    }

    #[test]
    fn resolution_prefix_uses_the_exact_source_and_rejects_invalid_offsets() {
        let home = private_home();
        let gctx = registry_context(home.path());
        let prefix = "# π\n[workspace]\n";
        let source = format!("{prefix}[profile.dev]\nopt-level = 0\n");
        let entry = Entry::for_resolution(&gctx, &source).unwrap();
        assert_ne!(entry.key, Entry::new(&gctx, &source).unwrap().key);
        assert_eq!(
            root_resolution_inputs(&gctx, &source, || Some(prefix)),
            prefix
        );
        assert_eq!(
            root_resolution_inputs(&gctx, &source, || panic!("expected hit")),
            prefix
        );
        let changed = format!("{source}[patch.crates-io]\n");
        assert_eq!(
            root_resolution_inputs(&gctx, &changed, || Some(&changed)),
            changed
        );
        // Valid digest but a split inside π, past EOF, or a truncated offset.
        for payload in [&3u32.to_le_bytes()[..], &u32::MAX.to_le_bytes(), &[0]] {
            entry.write_payload(payload).unwrap();
            assert_eq!(
                root_resolution_inputs(&gctx, &source, || Some(prefix)),
                prefix
            );
        }
    }

    #[test]
    fn registry_miss_preserves_complete_typed_and_syntax_errors() {
        let home = private_home();
        let gctx = registry_context(home.path());
        let source_id = crate::workspace::SourceId::for_registry(
            &url::Url::parse("https://example.invalid/index").unwrap(),
        )
        .unwrap();
        for contents in [
            "[package]\nname = []\n",
            "[package]\nname = 'p'\nversion = []\n",
            "[package]\nname = 'p'\nversion = '1.0.0'\n[dependencies]\na = 17\n",
            "# Καλημέρα\n[package]\nname = []\n",
            "# header\r\n[package]\r\nname = []\r\n",
            "[package]\nname = 'p'\nname = 'q'\n",
            "[package]\nname = \"bad\\q\"\n",
        ] {
            let expected = toml::de::Deserializer::parse(contents)
                .and_then(deserialize_toml)
                .unwrap_err();
            let actual =
                super::super::deserialize_without_document(contents, source_id, &gctx).unwrap_err();
            assert_eq!(actual, expected);
            assert_eq!(actual.to_string(), expected.to_string());
        }
        assert_eq!(
            fs::read_dir(gctx.registry_manifest_cache().unwrap())
                .unwrap()
                .count(),
            0
        );
    }

    #[test]
    fn registry_miss_and_hit_preserve_metadata_and_ignored_keys() {
        let home = private_home();
        let gctx = registry_context(home.path());
        let source_id = crate::workspace::SourceId::for_registry(
            &url::Url::parse("https://example.invalid/index").unwrap(),
        )
        .unwrap();
        let expected = deserialize_toml(toml::de::Deserializer::parse(SOURCE).unwrap()).unwrap();
        let cold = super::super::deserialize_without_document(SOURCE, source_id, &gctx).unwrap();
        assert_eq!(format!("{cold:?}"), format!("{expected:?}"));
        let paths = fs::read_dir(gctx.registry_manifest_cache().unwrap())
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect::<Vec<_>>();
        assert_eq!(paths.len(), 1);
        let before = fs::read(&paths[0]).unwrap();
        let inode = fs::metadata(&paths[0]).unwrap().ino();
        let warm = super::super::deserialize_without_document(SOURCE, source_id, &gctx).unwrap();
        assert_eq!(format!("{warm:?}"), format!("{expected:?}"));
        assert!(warm._unused_keys.contains("package.unknown"));
        assert_eq!(fs::read(&paths[0]).unwrap(), before);
        assert_eq!(fs::metadata(&paths[0]).unwrap().ino(), inode);
    }

    fn colliding_source(cache: &Path, source: &str, primary: &Path) -> String {
        for nonce in 0..262_144 {
            let contents = format!("{source}\n# deterministic collision {nonce}\n");
            let entry = Entry::at(cache, &contents);
            if entry.path == primary && entry.alternate != primary {
                return contents;
            }
        }
        panic!("bounded fixture search did not find a distinct alternate");
    }

    #[test]
    fn cached_member_uses_current_workspace_and_exact_source_spans() {
        let home = private_home();
        let root = home.path().join("Cargo.toml");
        let member_dir = home.path().join("member");
        fs::create_dir_all(member_dir.join("src")).unwrap();
        fs::write(member_dir.join("src/lib.rs"), "").unwrap();
        let member_source = "# π\n[package]\nname = 'member'\nversion.workspace = true\nedition = '2024'\nunknown = true\n";
        fs::write(member_dir.join("Cargo.toml"), member_source).unwrap();
        for version in ["1.2.3", "1.2.3", "3.2.1"] {
            let root_source = format!(
                "[workspace]\nmembers = ['member']\nresolver = '3'\n[workspace.package]\nversion = '{version}'\n"
            );
            fs::write(&root, &root_source).unwrap();
            let gctx = registry_context(home.path());
            let workspace = crate::workspace::Workspace::new(&root, &gctx).unwrap();
            let member = workspace.members().next().unwrap();
            assert_eq!(member.version().to_string(), version);
            let cache = gctx.registry_manifest_cache().unwrap();
            assert!(Entry::at(cache, &root_source).read().is_some());
            let parsed = Entry::at(cache, member_source).read().unwrap();
            assert!(parsed._unused_keys.contains("package.unknown"));
            let span = crate::diagnostics::get_key_value_span(
                member.manifest().document().unwrap(),
                &["package", "unknown"],
            )
            .unwrap();
            assert_eq!(&member_source[span.key], "unknown");
            let root_span = crate::diagnostics::get_key_value_span(
                workspace.root_maybe().document().unwrap(),
                &["workspace", "package", "version"],
            )
            .unwrap();
            assert_eq!(&root_source[root_span.value], format!("'{version}'"));
        }
    }

    #[test]
    fn registry_collision_single_parse_preserves_both_payloads() {
        let home = private_home();
        let gctx = registry_context(home.path());
        let source_id = crate::workspace::SourceId::for_registry(
            &url::Url::parse("https://example.invalid/index").unwrap(),
        )
        .unwrap();
        let cache = gctx.registry_manifest_cache().unwrap();
        super::super::deserialize_without_document(SOURCE, source_id, &gctx).unwrap();
        let first = Entry::at(cache, SOURCE);
        let before = fs::read(&first.path).unwrap();
        let first_inode = fs::metadata(&first.path).unwrap().ino();
        let source = colliding_source(
            cache,
            &SOURCE.replace("example", "second-fixture"),
            &first.path,
        );
        let second = Entry::at(cache, &source);
        let expected = deserialize_toml(toml::de::Deserializer::parse(&source).unwrap()).unwrap();
        let cold = super::super::deserialize_without_document(&source, source_id, &gctx).unwrap();
        assert_eq!(format!("{cold:?}"), format!("{expected:?}"));
        assert!(cold._unused_keys.contains("package.unknown"));
        let alternate = fs::read(&second.alternate).unwrap();
        let value: toml::Value = toml::from_str(&source).unwrap();
        assert_eq!(
            &alternate[MAGIC.len() + 64..],
            serde_json::to_vec(&(&value, &expected._unused_keys, Vec::<String>::new())).unwrap()
        );
        let alternate_inode = fs::metadata(&second.alternate).unwrap().ino();
        let warm = super::super::deserialize_without_document(&source, source_id, &gctx).unwrap();
        assert_eq!(format!("{warm:?}"), format!("{expected:?}"));
        assert_manifest(&first, SOURCE);
        assert_eq!(fs::read(&first.path).unwrap(), before);
        assert_eq!(fs::metadata(&first.path).unwrap().ino(), first_inode);
        assert_eq!(fs::read(&second.alternate).unwrap(), alternate);
        assert_eq!(
            fs::metadata(&second.alternate).unwrap().ino(),
            alternate_inode
        );
        assert_eq!(fs::read_dir(cache).unwrap().count(), 2);
    }

    #[test]
    fn registry_collision_errors_preserve_source_and_existing_entry() {
        let home = private_home();
        let gctx = registry_context(home.path());
        let source_id = crate::workspace::SourceId::for_registry(
            &url::Url::parse("https://example.invalid/index").unwrap(),
        )
        .unwrap();
        let cache = gctx.registry_manifest_cache().unwrap();
        super::super::deserialize_without_document(SOURCE, source_id, &gctx).unwrap();
        let first = Entry::at(cache, SOURCE);
        let before = fs::read(&first.path).unwrap();
        let inode = fs::metadata(&first.path).unwrap().ino();
        for invalid in [
            "# π\n[package]\nname = []\n",
            "[package]\nname = 'p'\nname = 'q'\n",
        ] {
            let source = colliding_source(cache, invalid, &first.path);
            let expected = toml::de::Deserializer::parse(&source)
                .and_then(deserialize_toml)
                .unwrap_err();
            let actual =
                super::super::deserialize_without_document(&source, source_id, &gctx).unwrap_err();
            assert_eq!(actual, expected);
            assert_eq!(actual.to_string(), expected.to_string());
            assert_eq!(fs::read_dir(cache).unwrap().count(), 1);
            assert_eq!(fs::read(&first.path).unwrap(), before);
            assert_eq!(fs::metadata(&first.path).unwrap().ino(), inode);
        }
    }
}
