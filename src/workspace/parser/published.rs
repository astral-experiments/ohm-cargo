//! Recover the TOML views of a fully specified, published registry manifest.
//!
//! The store path has already run the normal parser and all its validations.
//! Restrict replay to the subset where normalization needs no workspace,
//! target discovery, configuration lookup, or unstable feature decisions.

use cargo_util_schemas::manifest::{
    FeatureDefinition, InheritableDependency, InheritableField, PackageName, TomlDependency,
    TomlManifest, TomlPackageBuild, TomlProfile, TomlTarget,
};
use std::collections::BTreeMap;
use std::path::Path;

/// Check both views while they are available. Matching normalized paths by
/// their OS spelling avoids losing e.g. an explicit `./` in the original.
pub(crate) fn eligible(original: &TomlManifest, normalized: &TomlManifest) -> bool {
    let (Some(pkg), Some(expanded)) = (&original.package, &normalized.package) else {
        return false;
    };
    if original.workspace.is_some()
        || original.project.is_some()
        || original.cargo_features.is_some()
        || original
            .profile
            .as_ref()
            .is_some_and(|profiles| profiles.0.values().any(profile_needs_flags))
        || original.patch.is_some()
        || original.replace.is_some()
        || original.hints.is_some()
        || !original._unused_keys.is_empty()
        || original.normalized_lints().is_err()
        || original.dev_dependencies2.is_some()
        || original.build_dependencies2.is_some()
        || original.features.as_ref().is_some_and(|features| {
            features
                .values()
                .any(|f| matches!(f, FeatureDefinition::Metadata(_)))
        })
    {
        return false;
    }

    // Check the original fields before inheritance. Their value types differ.
    macro_rules! inherited {
        ($($field:ident),+) => {
            $(pkg.$field.as_ref().is_some_and(InheritableField::is_inherited))||+
        };
    }
    if pkg.workspace.is_some()
        || pkg.metabuild.is_some()
        || pkg.default_target.is_some()
        || pkg.forced_target.is_some()
        || pkg.im_a_teapot.is_some()
        || pkg._invalid_cargo_features.is_some()
        || pkg.name.as_ref().is_none_or(|name| name.contains(':'))
        || !matches!(pkg.normalized_version(), Ok(Some(_)))
        || !matches!(
            pkg.normalized_edition().ok().flatten().map(String::as_str),
            Some("2015" | "2018" | "2021" | "2024")
        )
        || inherited!(rust_version, authors, exclude, include, publish, description, homepage)
        || inherited!(documentation, keywords, categories, license, license_file, repository)
        // Only an explicitly disabled README or a filename is normalized.
        // An omitted key probes the directory and true becomes "README.md".
        || pkg.readme.is_none()
        || pkg.normalized_readme().is_err()
        || pkg.build != expanded.build
    {
        return false;
    }
    match &pkg.build {
        Some(TomlPackageBuild::Auto(false)) => {}
        Some(TomlPackageBuild::SingleScript(script)) if local(Path::new(script)) => {}
        _ => return false,
    }

    // These are the same conditions as targets::are_normalized_. A missing
    // table with discovery disabled represents an empty target list.
    if pkg.autolib != Some(false)
        || pkg.autobins != Some(false)
        || pkg.autoexamples != Some(false)
        || pkg.autotests != Some(false)
        || pkg.autobenches != Some(false)
        || !targets(original.lib.as_slice(), normalized.lib.as_slice())
    {
        return false;
    }
    for (before, after) in [
        (&original.bin, &normalized.bin),
        (&original.example, &normalized.example),
        (&original.test, &normalized.test),
        (&original.bench, &normalized.bench),
    ] {
        if !after
            .as_ref()
            .is_some_and(|after| targets(before.as_deref().unwrap_or_default(), after))
        {
            return false;
        }
    }

    original.dependencies.as_ref().is_none_or(dependencies)
        && original.dev_dependencies.as_ref().is_none_or(dependencies)
        && original
            .build_dependencies
            .as_ref()
            .is_none_or(dependencies)
        && original.target.as_ref().is_none_or(|tables| {
            tables.values().all(|t| {
                t.dev_dependencies2.is_none()
                    && t.build_dependencies2.is_none()
                    && t.dependencies.as_ref().is_none_or(dependencies)
                    && t.dev_dependencies.as_ref().is_none_or(dependencies)
                    && t.build_dependencies.as_ref().is_none_or(dependencies)
            })
        })
}

// Normalization copies profiles verbatim. Exclude every layer affected by
// validate_profile_layer's feature gates or the profile-hint-mostly-unused flag.
fn profile_needs_flags(profile: &TomlProfile) -> bool {
    profile.codegen_backend.is_some()
        || profile.rustflags.is_some()
        || profile.trim_paths.is_some()
        || profile.panic.as_deref() == Some("immediate-abort")
        || profile.hint_mostly_unused.is_some()
        || profile
            .build_override
            .as_deref()
            .is_some_and(profile_needs_flags)
        || profile
            .package
            .as_ref()
            .is_some_and(|packages| packages.values().any(profile_needs_flags))
}

fn local(path: &Path) -> bool {
    !path.as_os_str().is_empty()
        && path
            .components()
            .all(|c| matches!(c, std::path::Component::Normal(_)))
}

fn targets(before: &[TomlTarget], after: &[TomlTarget]) -> bool {
    before.len() == after.len()
        && before.iter().zip(after).all(|(a, b)| {
            let (Some(path), Some(normalized)) = (&a.path, &b.path) else {
                return false;
            };
            a.name.is_some()
                && a.name == b.name
                && a.filename.is_none()
                && a.edition.is_none()
                && local(&path.0)
                && path.0.as_os_str() == normalized.0.as_os_str()
        })
}

fn dependencies(table: &BTreeMap<PackageName, InheritableDependency>) -> bool {
    table.values().all(|dep| match dep {
        InheritableDependency::Inherit(_) => false,
        InheritableDependency::Value(TomlDependency::Simple(_)) => true,
        InheritableDependency::Value(TomlDependency::Detailed(d)) => {
            d.version.is_some()
                && d.registry.is_none()
                && d.registry_index.is_none()
                && d.path.is_none()
                && d.base.is_none()
                && d.git.is_none()
                && d.branch.is_none()
                && d.tag.is_none()
                && d.rev.is_none()
                && !d.builtin
                && d.public.is_none()
                && d.artifact.is_none()
                && d.lib.is_none()
                && d.target.is_none()
                && d._unused_keys.is_empty()
        }
    })
}

/// Only called for the same bytes previously accepted by `eligible`. All
/// target paths and package fields were already normalized. Unlike parsing a
/// new manifest this must never examine the filesystem or process environment.
pub(crate) fn tomls(contents: &str) -> (TomlManifest, TomlManifest) {
    let original = super::deserialize_toml(
        toml::de::Deserializer::parse(contents).expect("previously parsed registry manifest"),
    )
    .expect("previously validated registry manifest");
    let mut normalized = original.clone();
    normalized.bin.get_or_insert_default();
    normalized.example.get_or_insert_default();
    normalized.test.get_or_insert_default();
    normalized.bench.get_or_insert_default();
    normalized.target = normalized.target.filter(|targets| !targets.is_empty());
    (original, normalized)
}

#[cfg(test)]
mod tests {
    use super::{TomlManifest, eligible};
    use crate::GlobalContext;
    use crate::workspace::{EitherManifest, Manifest, SourceId, parser};
    use std::path::Path;

    const PUBLISHED: &str = r#"
[package]
name = "published"
edition = "2024"
rust-version = "1.85"
version = "1.0.0"
authors = ["Example"]
description = "Metadata visible through CARGO_PKG_DESCRIPTION"
autolib = false
autobins = false
autoexamples = false
autotests = false
autobenches = false
readme = false
build = "build.rs"

[package.metadata.docs.rs]
features = ["extra"]

[lib]
name = "published"
path = "src/lib.rs"

[[test]]
name = "smoke"
path = "tests/smoke.rs"

[features]
extra = ["dep:renamed"]

[dependencies.renamed]
package = "real-name"
version = "1"
optional = true

[target.'cfg(unix)'.build-dependencies]
helper = "2"

[lints.rust]
unsafe_code = "deny"
"#;

    fn parse(source: &str) -> TomlManifest {
        let doc = parser::parse_document(source).unwrap();
        parser::deserialize_toml(toml::de::Deserializer::from(doc)).unwrap()
    }

    fn context(root: &Path) -> GlobalContext {
        GlobalContext::new(
            cargo_util_terminal::Shell::new(),
            root.to_owned(),
            root.to_owned(),
        )
    }

    fn prepare(source: &str, gctx: &GlobalContext) -> Manifest {
        let registry =
            SourceId::for_registry(&"https://example.org/index".parse().unwrap()).unwrap();
        let EitherManifest::Real(manifest) = parser::prepare_manifest(
            &gctx.cwd().join("Cargo.toml"),
            registry,
            gctx,
            false,
            source.to_owned(),
            parse(source),
        )
        .unwrap() else {
            unreachable!()
        };
        manifest
    }

    #[test]
    fn published_roundtrip_matches_normalization() {
        let dir = tempfile::tempdir().unwrap();
        let mut gctx = context(dir.path());
        for mut source in [
            PUBLISHED.to_owned(),
            format!(
                "{PUBLISHED}\n[profile.release]\nlto = true\n\
                 [profile.release.build-override]\ndebug = false\n\
                 [profile.release.package.helper]\nopt-level = 2\n"
            ),
            PUBLISHED.replace("[lib]", "[lib]\nproc-macro = true"),
            PUBLISHED
                .replace("build = \"build.rs\"", "build = false")
                .replace("readme = false", "readme = \"README.md\"")
                .replace("2024", "2021"),
            PUBLISHED.replace(
                "[target.'cfg(unix)'.build-dependencies]\nhelper = \"2\"",
                "[target]",
            ),
        ] {
            gctx.nightly_features_allowed = false;
            let fresh = prepare(&source, &gctx);
            let registry = fresh.package_id().source_id();
            let bytes = fresh.pack_published(&gctx).unwrap();
            gctx.nightly_features_allowed = true;
            let hit = Manifest::unpack_published(&bytes, &mut source, registry, &gctx).unwrap();
            assert_eq!(hit.contents(), fresh.contents());
            assert_eq!(hit.package_id(), fresh.package_id());
            assert_eq!(hit.targets(), fresh.targets());
            assert_eq!(hit.dependencies(), fresh.dependencies());
            assert_eq!(hit.summary().features(), fresh.summary().features());
            assert_eq!(hit.lint_rustflags(), fresh.lint_rustflags());
            assert_eq!(hit.metadata(), fresh.metadata());
            assert_eq!(hit.custom_metadata(), fresh.custom_metadata());
            // Debug includes fields (such as unused keys) that serde omits.
            assert_eq!(
                format!("{:?}", hit.profiles()),
                format!("{:?}", fresh.profiles())
            );
            assert_eq!(
                format!("{:?}", hit.original_toml()),
                format!("{:?}", fresh.original_toml())
            );
            assert_eq!(
                format!("{:?}", hit.normalized_toml()),
                format!("{:?}", fresh.normalized_toml())
            );
        }
    }

    #[test]
    fn published_readme_and_build_discovery_depend_on_the_directory() {
        let dir = tempfile::tempdir().unwrap();
        let gctx = context(dir.path());
        for populated in [false, true] {
            if populated {
                std::fs::write(dir.path().join("README.txt"), "read me").unwrap();
                std::fs::write(dir.path().join("build.rs"), "fn main() {}").unwrap();
            }
            for (setting, expected, allowed) in [
                ("", populated.then_some("README.txt"), false),
                ("readme = true", Some("README.md"), false),
                ("readme = false", None, true),
                ("readme = \"guide.md\"", Some("guide.md"), true),
            ] {
                let m = prepare(&PUBLISHED.replace("readme = false", setting), &gctx);
                assert_eq!(m.metadata().readme.as_deref(), expected);
                assert_eq!(m.pack_published(&gctx).is_some(), allowed, "{setting}");
            }

            let m = prepare(&PUBLISHED.replace("build = \"build.rs\"", ""), &gctx);
            assert_eq!(m.targets().iter().any(|t| t.is_custom_build()), populated);
            assert!(m.pack_published(&gctx).is_none());
        }
    }

    #[test]
    fn published_rejects_external_inputs() {
        let dir = tempfile::tempdir().unwrap();
        let gctx = context(dir.path());
        let warning = prepare(&PUBLISHED.replace("unsafe_code", "unsafe-code"), &gctx);
        assert!(!warning.warnings().warnings().is_empty());
        assert!(warning.pack_published(&gctx).is_none());

        let published = prepare(PUBLISHED, &gctx);
        for setting in [
            "release.codegen-backend = \"llvm\"",
            "dev.build-override.rustflags = []",
            "dev.package.helper.trim-paths = \"object\"",
            "release.panic = \"immediate-abort\"",
            "dev.package.helper.hint-mostly-unused = true",
        ] {
            let original = parse(&format!("{PUBLISHED}\n[profile]\n{setting}"));
            assert!(
                !eligible(&original, published.normalized_toml()),
                "{setting}"
            );
        }
        for (from, to) in [
            ("autolib = false", ""),
            ("autoexamples = false", "autoexamples = true"),
            ("readme = false", "readme.workspace = true"),
            ("build = \"build.rs\"", "build = true"),
            ("edition = \"2024\"", "edition.workspace = true"),
            ("edition = \"2024\"", "edition = \"future\""),
            ("path = \"src/lib.rs\"", "path = \"./src/lib.rs\""),
            ("[lints.rust]", "[lints]\nworkspace = true\n[lints.rust]"),
            ("helper = \"2\"", "helper.workspace = true"),
            (
                "helper = \"2\"",
                "helper = { version = \"2\", path = \"near\" }",
            ),
            ("optional = true", "optional = true\nregistry = \"custom\""),
            ("optional = true", "optional = true\npublic = true"),
        ] {
            let original = parse(&PUBLISHED.replace(from, to));
            assert!(
                !eligible(&original, published.normalized_toml()),
                "{from} -> {to}"
            );
        }
    }
}
