use crate::prelude::*;
use cargo_test_support::project;
use cargo_test_support::str;

#[cargo_test]
fn with_repo() {
    let p = project()
        .file(
            "Cargo.toml",
            r#"
[package]
name = "cargo"
version = "0.0.1"
edition = "2015"
repository = "https://github.com/rust-lang/cargo/"
homepage = "https://github.com/rust-lang/cargo/"

[lints.cargo]
default = { level = "allow", priority = -1 }
redundant_homepage = "warn"
"#,
        )
        .file("src/main.rs", "fn main() {}")
        .file("README.md", "")
        .build();

    p.cargo("fetch")
        .with_stderr_data(str![[r#"
[WARNING] `package.homepage` is redundant with `package.repository`
 --> Cargo.toml:7:12
  |
6 | repository = "https://github.com/rust-lang/cargo/"
  |              -------------------------------------
7 | homepage = "https://github.com/rust-lang/cargo/"
  |            ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
  |
  = [NOTE] `cargo::redundant_homepage` is set to `warn` in `[lints]`
[HELP] consider removing `package.homepage`
[WARNING] `cargo` (manifest) generated 1 warning

"#]])
        .run();
}

#[cargo_test]
fn with_docs() {
    let p = project()
        .file(
            "Cargo.toml",
            r#"
[package]
name = "cargo"
version = "0.0.1"
edition = "2015"
documentation = "https://docs.rs/cargo/latest/cargo/"
homepage = "https://docs.rs/cargo/latest/cargo/"

[lints.cargo]
default = { level = "allow", priority = -1 }
redundant_homepage = "warn"
"#,
        )
        .file("src/main.rs", "fn main() {}")
        .file("README.md", "")
        .build();

    p.cargo("fetch")
        .with_stderr_data(str![[r#"
[WARNING] `package.homepage` is redundant with `package.documentation`
 --> Cargo.toml:7:12
  |
6 | documentation = "https://docs.rs/cargo/latest/cargo/"
  |                 -------------------------------------
7 | homepage = "https://docs.rs/cargo/latest/cargo/"
  |            ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
  |
  = [NOTE] `cargo::redundant_homepage` is set to `warn` in `[lints]`
[HELP] consider removing `package.homepage`
[WARNING] `cargo` (manifest) generated 1 warning

"#]])
        .run();
}

#[cargo_test]
fn inherited() {
    let p = project()
        .file(
            "Cargo.toml",
            r#"
[workspace.package]
documentation = "https://docs.rs/cargo/latest/cargo/"
homepage = "https://docs.rs/cargo/latest/cargo/"

[package]
name = "cargo"
version = "0.0.1"
edition = "2015"
documentation.workspace = true
homepage.workspace = true

[lints.cargo]
default = { level = "allow", priority = -1 }
redundant_homepage = "warn"
"#,
        )
        .file("src/main.rs", "fn main() {}")
        .file("README.md", "")
        .build();

    p.cargo("fetch")
        .with_stderr_data(str![[r#"
[WARNING] `package.homepage` is redundant with `package.documentation`
  --> Cargo.toml:11:1
   |
10 | documentation.workspace = true
   | -------------
11 | homepage.workspace = true
   | ^^^^^^^^
   |
   = [NOTE] `cargo::redundant_homepage` is set to `warn` in `[lints]`
[HELP] consider removing `package.homepage`
[WARNING] `cargo` (manifest) generated 1 warning

"#]])
        .run();
}

#[cargo_test]
fn inherited_match_changes_without_editing_the_member() {
    let p = project()
        .file(
            "member/Cargo.toml",
            r#"
[package]
name = "member"
version = "0.1.0"
edition = "2024"
homepage.workspace = true
documentation.workspace = true
repository.workspace = true

[lints.cargo]
redundant_homepage = "deny"
"#,
        )
        .file("member/src/lib.rs", "")
        .build();

    for field in ["documentation", "documentation", "repository"] {
        p.change_file(
            "Cargo.toml",
            &format!(
                r#"
[workspace]
members = ["member"]
resolver = "3"

[workspace.package]
documentation = "https://example.org/documentation"
repository = "https://example.org/repository"
homepage = "https://example.org/{field}"
"#
            ),
        );
        // Deny the lint so a cache hit must still fail before probing rustc.
        p.cargo("-Zohm-defaults fetch")
            .masquerade_as_nightly_cargo(&["ohm-defaults"])
            .with_status(101)
            .with_stderr_contains(format!(
                "[ERROR] `package.homepage` is redundant with `package.{field}`"
            ))
            .run();
    }
}
