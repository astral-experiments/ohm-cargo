use crate::prelude::*;
use cargo_test_support::registry::Package;
use cargo_test_support::{Execs, Project, basic_manifest, paths, project};
use std::path::{Path, PathBuf};
use std::{env, fs};

fn compiler() -> PathBuf {
    let helper = project()
        .at("stage-compiler")
        .file("Cargo.toml", &basic_manifest("stage-compiler", "0.1.0"))
        .file(
            "src/main.rs",
            r#"
            use std::{env, fs::OpenOptions, io::Write, process::{Command, exit}};

            fn main() {
                let mut args: Vec<String> = env::args().skip(1).collect();
                let wrapped = args.first().is_some_and(|arg| !arg.starts_with('-'));
                if wrapped {
                    args.remove(0);
                }
                if args.iter().any(|arg| arg == "-Zohm-shared-stages")
                    && (env::var_os("OHM_STAGES_UNSUPPORTED").is_some()
                        || (wrapped && env::var_os("OHM_WRAPPER_STAGES_UNSUPPORTED").is_some()))
                {
                    exit(1);
                }
                if let Some(name) = args.windows(2)
                    .find(|pair| pair[0] == "--crate-name")
                    .map(|pair| &pair[1])
                {
                    if name != "___" {
                        let mut log = OpenOptions::new().create(true).append(true)
                            .open(env::var_os("OHM_STAGES_LOG").unwrap()).unwrap();
                        // Keep concurrent compiler calls from interleaving arguments and newlines.
                        let record = format!("{}\n", args.join("\u{1f}"));
                        log.write_all(record.as_bytes()).unwrap();
                    }
                }
                args.retain(|arg| arg != "-Zohm-shared-stages" && arg != "-Zohm-check-relink-inputs");
                let status = Command::new(env::var_os("OHM_REAL_RUSTC").unwrap())
                    .args(args).status().unwrap();
                exit(status.code().unwrap_or(1));
            }
        "#,
        )
        .build();
    helper
        .cargo("-Zohm-defaults=no build")
        .masquerade_as_nightly_cargo(&["ohm-defaults"])
        .run();
    helper.bin("stage-compiler")
}

fn cargo(p: &Project, compiler: &Path, command: &str) -> Execs {
    let mut exec = p.cargo(&format!("-Zohm-defaults=no {command}"));
    exec.masquerade_as_nightly_cargo(&["ohm-defaults", "ohm-shared-stages", "relink-only"])
        .env("RUSTC", compiler)
        .env("RUSTC_BOOTSTRAP", "1")
        .env("CARGO_INCREMENTAL", "1")
        .env(
            "OHM_REAL_RUSTC",
            Path::new(&paths::sysroot())
                .join("bin/rustc")
                .with_extension(env::consts::EXE_EXTENSION),
        )
        .env("OHM_STAGES_LOG", paths::root().join("stages.log"));
    exec
}

fn invocations() -> Vec<Vec<String>> {
    fs::read_to_string(paths::root().join("stages.log"))
        .unwrap_or_default()
        .lines()
        .map(|line| line.split('\u{1f}').map(str::to_owned).collect())
        .collect()
}

fn clear_invocations() {
    fs::write(paths::root().join("stages.log"), "").unwrap();
}

fn app_library(calls: &[Vec<String>]) -> &Vec<String> {
    calls
        .iter()
        .find(|args| {
            args.windows(2)
                .any(|pair| pair == ["--crate-name", "stage_app"])
                && args.windows(2).any(|pair| pair == ["--crate-type", "lib"])
        })
        .unwrap()
}

fn option<'a>(args: &'a [String], prefix: &str) -> &'a str {
    args.iter()
        .find_map(|arg| arg.strip_prefix(prefix))
        .unwrap()
}

#[cargo_test]
fn check_and_build_share_compiler_identity_but_not_artifacts() {
    let compiler = compiler();
    let p = project()
        .file(
            "Cargo.toml",
            r#"
            [package]
            name = "stage-app"
            version = "0.1.0"
            edition = "2024"
            [dependencies]
            stage-dep = { path = "dep" }
            [build-dependencies]
            stage-dep = { path = "dep" }
            [profile.dev]
            debug = 2
            [profile.dev.build-override]
            debug = false
        "#,
        )
        .file(
            "src/lib.rs",
            "pub fn value() -> u32 { stage_dep::value() + 1 }",
        )
        .file(
            "src/main.rs",
            "fn main() { println!(\"{}\", stage_app::value()); }",
        )
        .file(
            "build.rs",
            "fn main() { assert_eq!(stage_dep::value(), 41); }",
        )
        .file("dep/Cargo.toml", &basic_manifest("stage-dep", "0.1.0"))
        .file("dep/src/lib.rs", "pub fn value() -> u32 { 41 }")
        .build();

    cargo(&p, &compiler, "-Zohm-shared-stages -Zrelink-only=yes check").run();
    let checked = invocations();
    assert!(!p.bin("stage-app").exists());
    assert!(
        app_library(&checked)
            .iter()
            .any(|arg| arg == "-Zohm-shared-stages")
    );
    assert!(
        checked
            .iter()
            .filter(|args| args
                .windows(2)
                .any(|pair| pair == ["--crate-name", "build_script_build"]))
            .all(|args| !args.iter().any(|arg| arg == "-Zohm-shared-stages"))
    );

    clear_invocations();
    cargo(&p, &compiler, "-Zohm-shared-stages -Zrelink-only=yes build").run();
    let built = invocations();
    let checked = app_library(&checked);
    let built = app_library(&built);
    for args in [checked, built] {
        assert!(args.iter().any(|arg| arg == "-Zohm-check-relink-inputs"));
    }
    assert_eq!(option(checked, "metadata="), option(built, "metadata="));
    assert_eq!(
        option(checked, "incremental="),
        option(built, "incremental=")
    );
    assert_ne!(
        option(checked, "extra-filename="),
        option(built, "extra-filename=")
    );
    p.process(&p.bin("stage-app"))
        .with_stdout_contains("42")
        .run();

    clear_invocations();
    cargo(&p, &compiler, "-Zohm-shared-stages -Zrelink-only=yes build").run();
    assert!(invocations().is_empty());

    p.change_file(
        "src/lib.rs",
        "pub fn value() -> u32 { stage_dep::value() + 2 }",
    );
    cargo(&p, &compiler, "-Zohm-shared-stages -Zrelink-only=yes check").run();
    cargo(&p, &compiler, "-Zohm-shared-stages -Zrelink-only=yes build").run();
    p.process(&p.bin("stage-app"))
        .with_stdout_contains("43")
        .run();
}

#[cargo_test]
fn unsupported_compilers_wrappers_and_default_commands_keep_modes_separate() {
    let compiler = compiler();
    for (name, flag, unsupported, wrapper) in [
        ("default", "", false, false),
        ("older", "-Zohm-shared-stages ", true, false),
        ("wrapper", "-Zohm-shared-stages ", false, true),
    ] {
        let p = project()
            .at(name)
            .file("src/lib.rs", "pub fn value() -> u32 { 1 }")
            .build();
        let mut phases = Vec::new();
        for action in ["check", "build"] {
            clear_invocations();
            let mut command = cargo(&p, &compiler, &format!("{flag}{action}"));
            if unsupported {
                command.env("OHM_STAGES_UNSUPPORTED", "1");
            }
            if wrapper {
                command.env("RUSTC_WORKSPACE_WRAPPER", &compiler);
            }
            command.run();
            let calls = invocations();
            assert!(
                calls
                    .iter()
                    .flatten()
                    .all(|arg| arg != "-Zohm-shared-stages")
            );
            phases.push(
                calls
                    .into_iter()
                    .find(|args| args.windows(2).any(|pair| pair == ["--crate-name", "foo"]))
                    .unwrap(),
            );
        }
        assert_ne!(
            option(&phases[0], "metadata="),
            option(&phases[1], "metadata=")
        );
    }
}

#[cargo_test]
fn workspace_wrapper_reuses_unwrapped_dependencies() {
    let compiler = compiler();
    Package::new("stage-dep", "0.1.0")
        .file("src/lib.rs", "pub fn value() -> u32 { 41 }")
        .publish();

    for action in ["check", "build"] {
        let p = project()
            .at(action)
            .file(
                "Cargo.toml",
                &format!(
                    "{}\n[dependencies]\nstage-dep = \"0.1.0\"\n\
                     [build-dependencies]\nstage-dep = \"0.1.0\"\n",
                    basic_manifest("stage-app", "0.1.0")
                ),
            )
            .file("src/lib.rs", "pub fn value() -> u32 { stage_dep::value() }")
            .file(
                "build.rs",
                "fn main() { assert_eq!(stage_dep::value(), 41); }",
            )
            .build();
        let command = format!("-Zohm-shared-stages {action}");

        clear_invocations();
        cargo(&p, &compiler, &command).run();
        let ordinary = invocations();
        assert!(ordinary.iter().any(|args| {
            args.windows(2)
                .any(|pair| pair == ["--crate-name", "stage_dep"])
        }));

        clear_invocations();
        cargo(&p, &compiler, &command)
            .env("RUSTC_WORKSPACE_WRAPPER", &compiler)
            .env("OHM_WRAPPER_STAGES_UNSUPPORTED", "1")
            .run();
        let wrapped = invocations();
        assert!(
            wrapped.iter().all(|args| !args
                .windows(2)
                .any(|pair| pair == ["--crate-name", "stage_dep"])),
            "the registry dependency should stay fresh"
        );
        let wrapped = app_library(&wrapped);
        assert!(wrapped.iter().all(|arg| arg != "-Zohm-shared-stages"));
        assert_ne!(
            option(app_library(&ordinary), "metadata="),
            option(wrapped, "metadata=")
        );

        clear_invocations();
        cargo(&p, &compiler, &command)
            .env("RUSTC_WORKSPACE_WRAPPER", &compiler)
            .env("OHM_WRAPPER_STAGES_UNSUPPORTED", "1")
            .run();
        cargo(&p, &compiler, &command).run();
        assert!(invocations().is_empty());
    }
}

#[cargo_test]
fn release_and_test_targets_do_not_share_stages() {
    let compiler = compiler();
    let p = project()
        .file(
            "src/lib.rs",
            "pub fn value() -> u32 { 1 } #[test] fn test() { assert_eq!(value(), 1); }",
        )
        .build();
    for command in [
        "check --release",
        "build --release",
        "check --tests",
        "test --no-run",
    ] {
        clear_invocations();
        cargo(&p, &compiler, &format!("-Zohm-shared-stages {command}")).run();
        let calls = invocations();
        let relevant = calls
            .iter()
            .filter(|args| command.contains("release") || args.iter().any(|arg| arg == "--test"));
        assert!(relevant.clone().count() > 0);
        assert!(relevant.flatten().all(|arg| arg != "-Zohm-shared-stages"));
    }
}

#[cargo_test]
fn new_dependencies_change_artifact_keys_without_renaming_local_symbols() {
    let compiler = compiler();
    let manifest = r#"
        [package]
        name = "stage-app"
        version = "0.1.0"
        edition = "2024"
        [profile.dev]
        opt-level = 1
        debug = false
        [dependencies]
    "#;
    let p = project()
        .file("Cargo.toml", manifest)
        .file("src/lib.rs", "pub fn value() -> u32 { 41 }")
        .file(
            "src/main.rs",
            "fn main() { println!(\"{}\", stage_app::value()); }",
        )
        .file("dep/Cargo.toml", &basic_manifest("stage-dep", "0.1.0"))
        .file("dep/src/lib.rs", "pub fn value() -> u32 { 42 }")
        .build();

    let build = |value: &str| {
        clear_invocations();
        cargo(&p, &compiler, "-Zohm-shared-stages build").run();
        p.process(&p.bin("stage-app"))
            .with_stdout_contains(value)
            .run();
        app_library(&invocations()).clone()
    };
    let first = build("41");
    p.change_file(
        "Cargo.toml",
        &format!("{manifest}\nstage-dep = {{ path = 'dep' }}"),
    );
    p.change_file("src/lib.rs", "pub fn value() -> u32 { stage_dep::value() }");
    let second = build("42");
    assert_eq!(option(&first, "metadata="), option(&second, "metadata="));
    assert_ne!(
        option(&first, "extra-filename="),
        option(&second, "extra-filename=")
    );

    // Only the dependency changes. Unchanged clients must see the new code.
    p.change_file("dep/Cargo.toml", &basic_manifest("stage-dep", "0.2.0"));
    p.change_file("dep/src/lib.rs", "pub fn value() -> u32 { 44 }");
    let upgraded = build("44");
    assert_eq!(option(&upgraded, "metadata="), option(&second, "metadata="));
    assert_ne!(
        option(&upgraded, "extra-filename="),
        option(&second, "extra-filename=")
    );

    p.change_file("Cargo.toml", manifest);
    p.change_file("src/lib.rs", "pub fn value() -> u32 { 43 }");
    let third = build("43");
    assert_eq!(option(&first, "metadata="), option(&third, "metadata="));
    assert_eq!(
        option(&first, "extra-filename="),
        option(&third, "extra-filename=")
    );
}

#[cargo_test]
fn local_units_with_different_dependency_features_keep_disjoint_symbols() {
    let compiler = compiler();
    let p = project()
        .file(
            "Cargo.toml",
            r#"
            [package]
            name = "root"
            version = "0.1.0"
            edition = "2024"
            [workspace]
            members = ["middle", "leaf"]
            resolver = "2"
            [profile.dev]
            opt-level = 1
            debug = false
            [profile.dev.build-override]
            opt-level = 1
            debug = false
            [dependencies]
            middle = { path = "middle" }
            leaf = { path = "leaf", features = ["enabled"] }
            [build-dependencies]
            middle = { path = "middle" }
            "#,
        )
        .file("src/main.rs", "fn main() { assert!(middle::enabled()); }")
        .file("build.rs", "fn main() { assert!(!middle::enabled()); }")
        .file(
            "middle/Cargo.toml",
            &format!(
                "{}\n[dependencies]\nleaf = {{ path = '../leaf' }}",
                basic_manifest("middle", "0.1.0")
            ),
        )
        .file(
            "middle/src/lib.rs",
            "pub fn enabled() -> bool { leaf::ENABLED }",
        )
        .file(
            "leaf/Cargo.toml",
            &format!(
                "{}\n[features]\nenabled = []",
                basic_manifest("leaf", "0.1.0")
            ),
        )
        .file(
            "leaf/src/lib.rs",
            r#"pub const ENABLED: bool = cfg!(feature = "enabled");"#,
        )
        .build();

    cargo(&p, &compiler, "-Zohm-shared-stages build -p root").run();
    p.process(&p.bin("root")).run();
    let calls = invocations();
    let middle: Vec<_> = calls
        .iter()
        .filter(|args| {
            args.windows(2)
                .any(|pair| pair == ["--crate-name", "middle"])
        })
        .collect();
    assert_eq!(middle.len(), 2);
    assert_ne!(
        option(middle[0], "metadata="),
        option(middle[1], "metadata=")
    );
}
