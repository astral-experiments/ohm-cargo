//! Tests for workspaces.

use std::env;
use std::fs;
#[cfg(unix)]
use std::io::Write as _;
#[cfg(unix)]
use std::process::{Command, Stdio};
#[cfg(unix)]
use std::sync::mpsc;
#[cfg(unix)]
use std::thread;

use crate::prelude::*;
use cargo_test_support::registry::{Package, registry_path};
use cargo_test_support::str;
use cargo_test_support::{
    ProjectBuilder, basic_lib_manifest, basic_manifest, git, paths, project, project_in_home,
    sleep_ms,
};
#[cfg(unix)]
use cargo_test_support::{retry, slow_cpu_multiplier};

#[cargo_test]
fn simple_explicit() {
    let p = project()
        .file(
            "Cargo.toml",
            r#"
                [package]
                name = "foo"
                version = "0.1.0"
                edition = "2015"
                authors = []

                [workspace]
                members = ["bar"]
            "#,
        )
        .file("src/main.rs", "fn main() {}")
        .file(
            "bar/Cargo.toml",
            r#"
                [package]
                name = "bar"
                version = "0.1.0"
                edition = "2015"
                authors = []
                workspace = ".."
            "#,
        )
        .file("bar/src/main.rs", "fn main() {}");
    let p = p.build();

    p.cargo("build").run();
    assert!(p.bin("foo").is_file());
    assert!(!p.bin("bar").is_file());

    p.cargo("build").cwd("bar").run();
    assert!(p.bin("foo").is_file());
    assert!(p.bin("bar").is_file());

    assert!(p.root().join("Cargo.lock").is_file());
    assert!(!p.root().join("bar/Cargo.lock").is_file());
}

#[cargo_test]
fn simple_explicit_default_members() {
    let p = project()
        .file(
            "Cargo.toml",
            r#"
                [package]
                name = "foo"
                version = "0.1.0"
                edition = "2015"
                authors = []

                [workspace]
                members = ["bar"]
                default-members = ["bar"]
            "#,
        )
        .file("src/main.rs", "fn main() {}")
        .file(
            "bar/Cargo.toml",
            r#"
                [package]
                name = "bar"
                version = "0.1.0"
                edition = "2015"
                authors = []
                workspace = ".."
            "#,
        )
        .file("bar/src/main.rs", "fn main() {}");
    let p = p.build();

    p.cargo("build").run();
    assert!(p.bin("bar").is_file());
    assert!(!p.bin("foo").is_file());
}

#[cargo_test]
fn non_virtual_default_members_build_other_member() {
    let p = project()
        .file(
            "Cargo.toml",
            r#"
                [package]
                name = "foo"
                version = "0.1.0"
                edition = "2015"
                authors = []

                [workspace]
                members = [".", "bar", "baz"]
                default-members = ["baz"]
            "#,
        )
        .file("src/main.rs", "fn main() {}")
        .file("bar/Cargo.toml", &basic_manifest("bar", "0.1.0"))
        .file("bar/src/lib.rs", "pub fn bar() {}")
        .file("baz/Cargo.toml", &basic_manifest("baz", "0.1.0"))
        .file("baz/src/lib.rs", "pub fn baz() {}")
        .build();

    p.cargo("check")
        .with_stderr_data(str![[r#"
[CHECKING] baz v0.1.0 ([ROOT]/foo/baz)
[FINISHED] `dev` profile [unoptimized + debuginfo] target(s) in [ELAPSED]s

"#]])
        .run();

    p.cargo("check --manifest-path bar/Cargo.toml")
        .with_stderr_data(str![[r#"
[CHECKING] bar v0.1.0 ([ROOT]/foo/bar)
[FINISHED] `dev` profile [unoptimized + debuginfo] target(s) in [ELAPSED]s

"#]])
        .run();
}

#[cargo_test]
fn non_virtual_default_members_build_root_project() {
    let p = project()
        .file(
            "Cargo.toml",
            r#"
                [package]
                name = "foo"
                version = "0.1.0"
                edition = "2015"
                authors = []

                [workspace]
                members = ["bar"]
                default-members = ["."]
            "#,
        )
        .file("src/main.rs", "fn main() {}")
        .file("bar/Cargo.toml", &basic_manifest("bar", "0.1.0"))
        .file("bar/src/lib.rs", "pub fn bar() {}")
        .build();

    p.cargo("check")
        .with_stderr_data(str![[r#"
[CHECKING] foo v0.1.0 ([ROOT]/foo)
[FINISHED] `dev` profile [unoptimized + debuginfo] target(s) in [ELAPSED]s

"#]])
        .run();
}

#[cargo_test]
fn inferred_root() {
    let p = project()
        .file(
            "Cargo.toml",
            r#"
                [package]
                name = "foo"
                version = "0.1.0"
                edition = "2015"
                authors = []

                [workspace]
                members = ["bar"]
            "#,
        )
        .file("src/main.rs", "fn main() {}")
        .file("bar/Cargo.toml", &basic_manifest("bar", "0.1.0"))
        .file("bar/src/main.rs", "fn main() {}");
    let p = p.build();

    p.cargo("build").run();
    assert!(p.bin("foo").is_file());
    assert!(!p.bin("bar").is_file());

    p.cargo("build").cwd("bar").run();
    assert!(p.bin("foo").is_file());
    assert!(p.bin("bar").is_file());

    assert!(p.root().join("Cargo.lock").is_file());
    assert!(!p.root().join("bar/Cargo.lock").is_file());
}

#[cargo_test]
fn inferred_path_dep() {
    let p = project()
        .file(
            "Cargo.toml",
            r#"
                [package]
                name = "foo"
                version = "0.1.0"
                edition = "2015"
                authors = []

                [dependencies]
                bar = { path = "bar" }

                [workspace]
            "#,
        )
        .file("src/main.rs", "fn main() {}")
        .file("bar/Cargo.toml", &basic_manifest("bar", "0.1.0"))
        .file("bar/src/main.rs", "fn main() {}")
        .file("bar/src/lib.rs", "");
    let p = p.build();

    p.cargo("build").run();
    assert!(p.bin("foo").is_file());
    assert!(!p.bin("bar").is_file());

    p.cargo("build").cwd("bar").run();
    assert!(p.bin("foo").is_file());
    assert!(p.bin("bar").is_file());

    assert!(p.root().join("Cargo.lock").is_file());
    assert!(!p.root().join("bar/Cargo.lock").is_file());
}

#[cargo_test]
fn transitive_path_dep() {
    let p = project()
        .file(
            "Cargo.toml",
            r#"
                [package]
                name = "foo"
                version = "0.1.0"
                edition = "2015"
                authors = []

                [dependencies]
                bar = { path = "bar" }

                [workspace]
            "#,
        )
        .file("src/main.rs", "fn main() {}")
        .file(
            "bar/Cargo.toml",
            r#"
                [package]
                name = "bar"
                version = "0.1.0"
                edition = "2015"
                authors = []

                [dependencies]
                baz = { path = "../baz" }
            "#,
        )
        .file("bar/src/main.rs", "fn main() {}")
        .file("bar/src/lib.rs", "")
        .file("baz/Cargo.toml", &basic_manifest("baz", "0.1.0"))
        .file("baz/src/main.rs", "fn main() {}")
        .file("baz/src/lib.rs", "");
    let p = p.build();

    p.cargo("build").run();
    assert!(p.bin("foo").is_file());
    assert!(!p.bin("bar").is_file());
    assert!(!p.bin("baz").is_file());

    p.cargo("build").cwd("bar").run();
    assert!(p.bin("foo").is_file());
    assert!(p.bin("bar").is_file());
    assert!(!p.bin("baz").is_file());

    p.cargo("build").cwd("baz").run();
    assert!(p.bin("foo").is_file());
    assert!(p.bin("bar").is_file());
    assert!(p.bin("baz").is_file());

    assert!(p.root().join("Cargo.lock").is_file());
    assert!(!p.root().join("bar/Cargo.lock").is_file());
    assert!(!p.root().join("baz/Cargo.lock").is_file());
}

#[cargo_test]
fn parent_pointer_works() {
    let p = project()
        .file(
            "foo/Cargo.toml",
            r#"
                [package]
                name = "foo"
                version = "0.1.0"
                edition = "2015"
                authors = []

                [dependencies]
                bar = { path = "../bar" }

                [workspace]
            "#,
        )
        .file("foo/src/main.rs", "fn main() {}")
        .file(
            "bar/Cargo.toml",
            r#"
                [package]
                name = "bar"
                version = "0.1.0"
                edition = "2015"
                authors = []
                workspace = "../foo"
            "#,
        )
        .file("bar/src/main.rs", "fn main() {}")
        .file("bar/src/lib.rs", "");
    let p = p.build();

    p.cargo("build").cwd("foo").run();
    p.cargo("build").cwd("bar").run();
    assert!(p.root().join("foo/Cargo.lock").is_file());
    assert!(!p.root().join("bar/Cargo.lock").is_file());
}

#[cargo_test]
fn same_names_in_workspace() {
    let p = project()
        .file(
            "Cargo.toml",
            r#"
                [package]
                name = "foo"
                version = "0.1.0"
                edition = "2015"
                authors = []

                [workspace]
                members = ["bar"]
            "#,
        )
        .file("src/main.rs", "fn main() {}")
        .file(
            "bar/Cargo.toml",
            r#"
                [package]
                name = "foo"
                version = "0.1.0"
                edition = "2015"
                authors = []
                workspace = ".."
            "#,
        )
        .file("bar/src/main.rs", "fn main() {}");
    let p = p.build();

    p.cargo("check")
        .with_status(101)
        .with_stderr_data(str![[r#"
[ERROR] two packages named `foo` in this workspace:
- [ROOT]/foo/bar/Cargo.toml
- [ROOT]/foo/Cargo.toml

"#]])
        .run();
}

#[cargo_test]
fn parent_doesnt_point_to_child() {
    let p = project()
        .file(
            "Cargo.toml",
            r#"
                [package]
                name = "foo"
                version = "0.1.0"
                edition = "2015"
                authors = []

                [workspace]
            "#,
        )
        .file("src/main.rs", "fn main() {}")
        .file("bar/Cargo.toml", &basic_manifest("bar", "0.1.0"))
        .file("bar/src/main.rs", "fn main() {}");
    let p = p.build();

    p.cargo("check")
        .cwd("bar")
        .with_status(101)
        .with_stderr_data(str![[r#"
[ERROR] current package believes it's in a workspace when it's not:
current:   [ROOT]/foo/bar/Cargo.toml
workspace: [ROOT]/foo/Cargo.toml

this may be fixable by ensuring that this crate is depended on by the workspace root: [ROOT]/foo/Cargo.toml
Alternatively, to keep it out of the workspace, add the package to the `workspace.exclude` array, or add an empty `[workspace]` table to the package's manifest.

"#]])
        .run();
}

#[cargo_test]
fn invalid_parent_pointer() {
    let p = project()
        .file(
            "Cargo.toml",
            r#"
                [package]
                name = "foo"
                version = "0.1.0"
                edition = "2015"
                authors = []
                workspace = "foo"
            "#,
        )
        .file("src/main.rs", "fn main() {}");
    let p = p.build();

    p.cargo("check")
        .with_status(101)
        .with_stderr_data(str![[r#"
[ERROR] failed to read `[ROOT]/foo/foo/Cargo.toml`

Caused by:
  [NOT_FOUND]

"#]])
        .run();
}

#[cargo_test]
fn invalid_members() {
    let p = project()
        .file(
            "Cargo.toml",
            r#"
                [package]
                name = "foo"
                version = "0.1.0"
                edition = "2015"
                authors = []

                [workspace]
                members = ["foo"]
            "#,
        )
        .file("src/main.rs", "fn main() {}");
    let p = p.build();

    p.cargo("check")
        .with_status(101)
        .with_stderr_data(str![[r#"
[ERROR] failed to load manifest for workspace member `[ROOT]/foo/foo`
referenced by workspace at `[ROOT]/foo/Cargo.toml`

Caused by:
  failed to read `[ROOT]/foo/foo/Cargo.toml`

Caused by:
  [NOT_FOUND]

"#]])
        .run();
}

#[cargo_test]
fn bare_workspace_ok() {
    let p = project()
        .file(
            "Cargo.toml",
            r#"
                [package]
                name = "foo"
                version = "0.1.0"
                edition = "2015"
                authors = []

                [workspace]
            "#,
        )
        .file("src/main.rs", "fn main() {}");
    let p = p.build();

    p.cargo("check").run();
}

#[cargo_test]
fn two_roots() {
    let p = project()
        .file(
            "Cargo.toml",
            r#"
                [package]
                name = "foo"
                version = "0.1.0"
                edition = "2015"
                authors = []

                [workspace]
                members = ["bar"]
            "#,
        )
        .file("src/main.rs", "fn main() {}")
        .file(
            "bar/Cargo.toml",
            r#"
                [package]
                name = "bar"
                version = "0.1.0"
                edition = "2015"
                authors = []

                [workspace]
                members = [".."]
            "#,
        )
        .file("bar/src/main.rs", "fn main() {}");
    let p = p.build();

    p.cargo("check")
        .with_status(101)
        .with_stderr_data(str![[r#"
[ERROR] multiple workspace roots found in the same workspace:
  [ROOT]/foo/bar
  [ROOT]/foo

"#]])
        .run();
}

#[cargo_test]
fn workspace_isnt_root() {
    let p = project()
        .file(
            "Cargo.toml",
            r#"
                [package]
                name = "foo"
                version = "0.1.0"
                edition = "2015"
                authors = []
                workspace = "bar"
            "#,
        )
        .file("src/main.rs", "fn main() {}")
        .file("bar/Cargo.toml", &basic_manifest("bar", "0.1.0"))
        .file("bar/src/main.rs", "fn main() {}");
    let p = p.build();

    p.cargo("check")
        .with_status(101)
        .with_stderr_data(str![[r#"
[ERROR] root of a workspace inferred but wasn't a root: [ROOT]/foo/bar/Cargo.toml

"#]])
        .run();
}

#[cargo_test]
fn dangling_member() {
    let p = project()
        .file(
            "Cargo.toml",
            r#"
                [package]
                name = "foo"
                version = "0.1.0"
                edition = "2015"
                authors = []

                [workspace]
                members = ["bar"]
            "#,
        )
        .file("src/main.rs", "fn main() {}")
        .file(
            "bar/Cargo.toml",
            r#"
                [package]
                name = "bar"
                version = "0.1.0"
                edition = "2015"
                authors = []
                workspace = "../baz"
            "#,
        )
        .file("bar/src/main.rs", "fn main() {}")
        .file(
            "baz/Cargo.toml",
            r#"
                [package]
                name = "baz"
                version = "0.1.0"
                edition = "2015"
                authors = []
                workspace = "../baz"
            "#,
        )
        .file("baz/src/main.rs", "fn main() {}");
    let p = p.build();

    p.cargo("check")
        .with_status(101)
        .with_stderr_data(str![[r#"
[ERROR] package `[ROOT]/foo/bar/Cargo.toml` is a member of the wrong workspace
expected: [ROOT]/foo/Cargo.toml
actual:   [ROOT]/foo/baz/Cargo.toml

"#]])
        .run();
}

#[cargo_test]
fn cycle() {
    let p = project()
        .file(
            "Cargo.toml",
            r#"
                [package]
                name = "foo"
                version = "0.1.0"
                edition = "2015"
                authors = []
                workspace = "bar"
            "#,
        )
        .file("src/main.rs", "fn main() {}")
        .file(
            "bar/Cargo.toml",
            r#"
                [package]
                name = "bar"
                version = "0.1.0"
                edition = "2015"
                authors = []
                workspace = ".."
            "#,
        )
        .file("bar/src/main.rs", "fn main() {}");
    let p = p.build();

    p.cargo("check")
        .with_status(101)
        .with_stderr_data(str![[r#"
[ERROR] root of a workspace inferred but wasn't a root: [ROOT]/foo/bar/Cargo.toml

"#]])
        .run();
}

#[cargo_test]
fn share_dependencies() {
    let p = project()
        .file(
            "Cargo.toml",
            r#"
                [package]
                name = "foo"
                version = "0.1.0"
                edition = "2015"
                authors = []

                [dependencies]
                dep1 = "0.1"

                [workspace]
                members = ["bar"]

                [lints.cargo]
                default = "allow"
            "#,
        )
        .file("src/main.rs", "fn main() {}")
        .file(
            "bar/Cargo.toml",
            r#"
                [package]
                name = "bar"
                version = "0.1.0"
                edition = "2015"
                authors = []

                [dependencies]
                dep1 = "< 0.1.5"

                [lints.cargo]
                default = "allow"
            "#,
        )
        .file("bar/src/main.rs", "fn main() {}");
    let p = p.build();

    Package::new("dep1", "0.1.3").publish();
    Package::new("dep1", "0.1.8").publish();

    p.cargo("check")
        .with_stderr_data(str![[r#"
[UPDATING] `dummy-registry` index
[LOCKING] 1 package to highest compatible version
[ADDING] dep1 v0.1.3 (available: v0.1.8)
[DOWNLOADING] crates ...
[DOWNLOADED] dep1 v0.1.3 (registry `dummy-registry`)
[CHECKING] dep1 v0.1.3
[CHECKING] foo v0.1.0 ([ROOT]/foo)
[FINISHED] `dev` profile [unoptimized + debuginfo] target(s) in [ELAPSED]s

"#]])
        .run();
}

#[cargo_test]
fn fetch_fetches_all() {
    let p = project()
        .file(
            "Cargo.toml",
            r#"
                [package]
                name = "foo"
                version = "0.1.0"
                edition = "2015"
                authors = []

                [workspace]
                members = ["bar"]
            "#,
        )
        .file("src/main.rs", "fn main() {}")
        .file(
            "bar/Cargo.toml",
            r#"
                [package]
                name = "bar"
                version = "0.1.0"
                edition = "2015"
                authors = []

                [dependencies]
                dep1 = "*"
            "#,
        )
        .file("bar/src/main.rs", "fn main() {}");
    let p = p.build();

    Package::new("dep1", "0.1.3").publish();

    p.cargo("fetch")
        .with_stderr_data(str![[r#"
[UPDATING] `dummy-registry` index
[LOCKING] 1 package to highest compatible version
[DOWNLOADING] crates ...
[DOWNLOADED] dep1 v0.1.3 (registry `dummy-registry`)

"#]])
        .run();
}

#[cargo_test]
fn lock_works_for_everyone() {
    let p = project()
        .file(
            "Cargo.toml",
            r#"
                [package]
                name = "foo"
                version = "0.1.0"
                edition = "2015"
                authors = []

                [dependencies]
                dep2 = "0.1"

                [workspace]
                members = ["bar"]

                [lints.cargo]
                default = "allow"
            "#,
        )
        .file("src/main.rs", "fn main() {}")
        .file(
            "bar/Cargo.toml",
            r#"
                [package]
                name = "bar"
                version = "0.1.0"
                edition = "2015"
                authors = []

                [dependencies]
                dep1 = "0.1"

                [lints.cargo]
                default = "allow"
            "#,
        )
        .file("bar/src/main.rs", "fn main() {}");
    let p = p.build();

    Package::new("dep1", "0.1.0").publish();
    Package::new("dep2", "0.1.0").publish();

    p.cargo("generate-lockfile")
        .with_stderr_data(str![[r#"
[UPDATING] `dummy-registry` index
[LOCKING] 2 packages to highest compatible versions

"#]])
        .run();

    Package::new("dep1", "0.1.1").publish();
    Package::new("dep2", "0.1.1").publish();

    p.cargo("check")
        .with_stderr_data(str![[r#"
[DOWNLOADING] crates ...
[DOWNLOADED] dep2 v0.1.0 (registry `dummy-registry`)
[CHECKING] dep2 v0.1.0
[CHECKING] foo v0.1.0 ([ROOT]/foo)
[FINISHED] `dev` profile [unoptimized + debuginfo] target(s) in [ELAPSED]s

"#]])
        .run();

    p.cargo("check")
        .cwd("bar")
        .with_stderr_data(str![[r#"
[DOWNLOADING] crates ...
[DOWNLOADED] dep1 v0.1.0 (registry `dummy-registry`)
[CHECKING] dep1 v0.1.0
[CHECKING] bar v0.1.0 ([ROOT]/foo/bar)
[FINISHED] `dev` profile [unoptimized + debuginfo] target(s) in [ELAPSED]s

"#]])
        .run();
}

#[cargo_test]
fn virtual_works() {
    let p = project()
        .file(
            "Cargo.toml",
            r#"
                [workspace]
                members = ["bar"]
            "#,
        )
        .file("bar/Cargo.toml", &basic_manifest("bar", "0.1.0"))
        .file("bar/src/main.rs", "fn main() {}");
    let p = p.build();
    p.cargo("build").cwd("bar").run();
    assert!(p.root().join("Cargo.lock").is_file());
    assert!(p.bin("bar").is_file());
    assert!(!p.root().join("bar/Cargo.lock").is_file());
}

#[cargo_test]
fn explicit_package_argument_works_with_virtual_manifest() {
    let p = project()
        .file(
            "Cargo.toml",
            r#"
                [workspace]
                members = ["bar"]
            "#,
        )
        .file("bar/Cargo.toml", &basic_manifest("bar", "0.1.0"))
        .file("bar/src/main.rs", "fn main() {}");
    let p = p.build();
    p.cargo("build --package bar").run();
    assert!(p.root().join("Cargo.lock").is_file());
    assert!(p.bin("bar").is_file());
    assert!(!p.root().join("bar/Cargo.lock").is_file());
}

#[cargo_test]
fn virtual_misconfigure() {
    let p = project()
        .file(
            "Cargo.toml",
            r#"
                [workspace]
            "#,
        )
        .file("bar/Cargo.toml", &basic_manifest("bar", "0.1.0"))
        .file("bar/src/main.rs", "fn main() {}");
    let p = p.build();
    p.cargo("check")
        .cwd("bar")
        .with_status(101)
        .with_stderr_data(str![[r#"
[ERROR] current package believes it's in a workspace when it's not:
current:   [ROOT]/foo/bar/Cargo.toml
workspace: [ROOT]/foo/Cargo.toml

this may be fixable by adding `bar` to the `workspace.members` array of the manifest located at: [ROOT]/foo/Cargo.toml
Alternatively, to keep it out of the workspace, add the package to the `workspace.exclude` array, or add an empty `[workspace]` table to the package's manifest.

"#]])
        .run();
}

#[cargo_test]
fn virtual_build_all_implied() {
    let p = project()
        .file(
            "Cargo.toml",
            r#"
                [workspace]
                members = ["bar"]
            "#,
        )
        .file("bar/Cargo.toml", &basic_manifest("bar", "0.1.0"))
        .file("bar/src/main.rs", "fn main() {}");
    let p = p.build();
    p.cargo("check").run();
}

#[cargo_test]
fn virtual_default_members() {
    let p = project()
        .file(
            "Cargo.toml",
            r#"
                [workspace]
                members = ["bar", "baz"]
                default-members = ["bar"]
            "#,
        )
        .file("bar/Cargo.toml", &basic_manifest("bar", "0.1.0"))
        .file("baz/Cargo.toml", &basic_manifest("baz", "0.1.0"))
        .file("bar/src/main.rs", "fn main() {}")
        .file("baz/src/main.rs", "fn main() {}");
    let p = p.build();
    p.cargo("build").run();
    assert!(p.bin("bar").is_file());
    assert!(!p.bin("baz").is_file());
}

#[cargo_test]
fn virtual_default_member_is_not_a_member() {
    let p = project()
        .file(
            "Cargo.toml",
            r#"
                [workspace]
                members = ["bar"]
                default-members = ["something-else"]
            "#,
        )
        .file("bar/Cargo.toml", &basic_manifest("bar", "0.1.0"))
        .file("bar/src/main.rs", "fn main() {}");
    let p = p.build();
    p.cargo("check")
        .with_status(101)
        .with_stderr_data(str![[r#"
[ERROR] package `[ROOT]/foo/something-else` is listed in default-members but is not a member
for workspace at `[ROOT]/foo/Cargo.toml`.

"#]])
        .run();
}

#[cargo_test]
fn virtual_default_members_build_other_member() {
    let p = project()
        .file(
            "Cargo.toml",
            r#"
                [workspace]
                members = ["bar", "baz"]
                default-members = ["baz"]
            "#,
        )
        .file("bar/Cargo.toml", &basic_manifest("bar", "0.1.0"))
        .file("bar/src/lib.rs", "pub fn bar() {}")
        .file("baz/Cargo.toml", &basic_manifest("baz", "0.1.0"))
        .file("baz/src/lib.rs", "pub fn baz() {}")
        .build();

    p.cargo("check --manifest-path bar/Cargo.toml")
        .with_stderr_data(str![[r#"
[CHECKING] bar v0.1.0 ([ROOT]/foo/bar)
[FINISHED] `dev` profile [unoptimized + debuginfo] target(s) in [ELAPSED]s

"#]])
        .run();
}

#[cargo_test]
fn virtual_build_no_members() {
    let p = project().file(
        "Cargo.toml",
        r#"
            [workspace]
        "#,
    );
    let p = p.build();
    p.cargo("check")
        .with_status(101)
        .with_stderr_data(str![[r#"
[ERROR] manifest path `[ROOT]/foo` contains no package: The manifest is virtual, and the workspace has no members.

"#]])
        .run();
}

#[cargo_test]
fn include_virtual() {
    let p = project()
        .file(
            "Cargo.toml",
            r#"
                [package]
                name = "bar"
                version = "0.1.0"
                edition = "2015"
                authors = []
                [workspace]
                members = ["bar"]
            "#,
        )
        .file("src/main.rs", "")
        .file(
            "bar/Cargo.toml",
            r#"
                [workspace]
            "#,
        );
    let p = p.build();
    p.cargo("check")
        .with_status(101)
        .with_stderr_data(str![[r#"
[ERROR] multiple workspace roots found in the same workspace:
  [ROOT]/foo/bar
  [ROOT]/foo

"#]])
        .run();
}

#[cargo_test]
fn members_include_path_deps() {
    let p = project()
        .file(
            "Cargo.toml",
            r#"
                [package]
                name = "foo"
                version = "0.1.0"
                edition = "2015"
                authors = []

                [workspace]
                members = ["p1"]

                [dependencies]
                p3 = { path = "p3" }
            "#,
        )
        .file("src/lib.rs", "")
        .file(
            "p1/Cargo.toml",
            r#"
                [package]
                name = "p1"
                version = "0.1.0"
                edition = "2015"
                authors = []

                [dependencies]
                p2 = { path = "../p2" }
            "#,
        )
        .file("p1/src/lib.rs", "")
        .file("p2/Cargo.toml", &basic_manifest("p2", "0.1.0"))
        .file("p2/src/lib.rs", "")
        .file("p3/Cargo.toml", &basic_manifest("p3", "0.1.0"))
        .file("p3/src/lib.rs", "");
    let p = p.build();

    p.cargo("check").cwd("p1").run();
    p.cargo("check").cwd("p2").run();
    p.cargo("check").cwd("p3").run();
    p.cargo("check").run();

    assert!(p.root().join("target").is_dir());
    assert!(!p.root().join("p1/target").is_dir());
    assert!(!p.root().join("p2/target").is_dir());
    assert!(!p.root().join("p3/target").is_dir());
}

#[cargo_test]
fn new_creates_members_list() {
    let p = project()
        .file(
            "Cargo.toml",
            r#"
                [package]
                name = "foo"
                version = "0.1.0"
                edition = "2015"
                authors = []

                [workspace]
            "#,
        )
        .file("src/lib.rs", "");
    let p = p.build();

    p.cargo("new --lib bar").with_stderr_data(str![[r#"
[CREATING] library `bar` package
[ADDING] `bar` as member of workspace at `[ROOT]/foo`
[NOTE] see more `Cargo.toml` keys and their definitions at https://doc.rust-lang.org/cargo/reference/manifest.html

"#]]).run();
}

#[cargo_test]
fn new_warning_with_corrupt_ws() {
    let p = project().file("Cargo.toml", "asdf").build();
    p.cargo("new bar").with_stderr_data(str![[r#"
[CREATING] binary (application) `bar` package
[ERROR] key with no value, expected `=`
 --> Cargo.toml:1:5
  |
1 | asdf
  |     ^
[WARNING] compiling this new package may not work due to invalid workspace configuration

failed searching for potential workspace
package manifest: `[ROOT]/foo/bar/Cargo.toml`
invalid potential workspace manifest: `[ROOT]/foo/Cargo.toml`

[HELP] to avoid searching for a non-existent workspace, add `[workspace]` to the package manifest
[NOTE] see more `Cargo.toml` keys and their definitions at https://doc.rust-lang.org/cargo/reference/manifest.html

"#]]).run();
}

#[cargo_test]
fn lock_doesnt_change_depending_on_crate() {
    let p = project()
        .file(
            "Cargo.toml",
            r#"
                [package]
                name = "foo"
                version = "0.1.0"
                edition = "2015"
                authors = []

                [workspace]
                members = ['baz']

                [dependencies]
                foo = "*"
            "#,
        )
        .file("src/lib.rs", "")
        .file(
            "baz/Cargo.toml",
            r#"
                [package]
                name = "baz"
                version = "0.1.0"
                edition = "2015"
                authors = []

                [dependencies]
                bar = "*"
            "#,
        )
        .file("baz/src/lib.rs", "");
    let p = p.build();

    Package::new("foo", "1.0.0").publish();
    Package::new("bar", "1.0.0").publish();

    p.cargo("check").run();

    let lockfile = p.read_lockfile();

    p.cargo("check").cwd("baz").run();

    let lockfile2 = p.read_lockfile();

    assert_eq!(lockfile, lockfile2);
}

#[cargo_test]
fn rebuild_please() {
    let p = project()
        .file(
            "Cargo.toml",
            r#"
                [workspace]
                members = ['lib', 'bin']
            "#,
        )
        .file("lib/Cargo.toml", &basic_manifest("lib", "0.1.0"))
        .file(
            "lib/src/lib.rs",
            r#"
                pub fn foo() -> u32 { 0 }
            "#,
        )
        .file(
            "bin/Cargo.toml",
            r#"
                [package]
                name = "bin"
                version = "0.1.0"
                edition = "2015"

                [dependencies]
                lib = { path = "../lib" }
            "#,
        )
        .file(
            "bin/src/main.rs",
            r#"
                extern crate lib;

                fn main() {
                    assert_eq!(lib::foo(), 0);
                }
            "#,
        );
    let p = p.build();

    p.cargo("run").cwd("bin").run();

    sleep_ms(1000);

    p.change_file("lib/src/lib.rs", "pub fn foo() -> u32 { 1 }");

    p.cargo("build").cwd("lib").run();

    p.cargo("run")
        .cwd("bin")
        .with_status(101)
        .with_stderr_data(str![[r#"
...
assertion[..]
...
"#]])
        .run();
}

#[cargo_test]
fn workspace_in_git() {
    let git_project = git::new("dep1", |project| {
        project
            .file(
                "Cargo.toml",
                r#"
                    [workspace]
                    members = ["foo"]
                "#,
            )
            .file("foo/Cargo.toml", &basic_manifest("foo", "0.1.0"))
            .file("foo/src/lib.rs", "")
    });
    let p = project()
        .file(
            "Cargo.toml",
            &format!(
                r#"
                    [package]
                    name = "lib"
                    version = "0.1.0"
                    edition = "2015"

                    [dependencies.foo]
                    git = '{}'
                "#,
                git_project.url()
            ),
        )
        .file(
            "src/lib.rs",
            r#"
                pub fn foo() -> u32 { 0 }
            "#,
        );
    let p = p.build();

    p.cargo("check").run();
}

#[cargo_test]
fn lockfile_can_specify_nonexistent_members() {
    let p = project()
        .file(
            "Cargo.toml",
            r#"
                [workspace]
                members = ["a"]
            "#,
        )
        .file("a/Cargo.toml", &basic_manifest("a", "0.1.0"))
        .file("a/src/main.rs", "fn main() {}")
        .file(
            "Cargo.lock",
            r#"
                [[package]]
                name = "a"
                version = "0.1.0"

                [[package]]
                name = "b"
                version = "0.1.0"
            "#,
        );

    let p = p.build();

    p.cargo("check").cwd("a").run();
}

#[cargo_test]
fn you_cannot_generate_lockfile_for_empty_workspaces() {
    let p = project()
        .file(
            "Cargo.toml",
            r#"
                [workspace]
            "#,
        )
        .file("bar/Cargo.toml", &basic_manifest("foo", "0.1.0"))
        .file("bar/src/main.rs", "fn main() {}");
    let p = p.build();

    p.cargo("update")
        .with_status(101)
        .with_stderr_data(str![[r#"
[ERROR] you can't generate a lockfile for an empty workspace.

"#]])
        .run();
}

#[cargo_test]
fn workspace_with_transitive_dev_deps() {
    let p = project()
        .file(
            "Cargo.toml",
            r#"
                [package]
                name = "foo"
                version = "0.5.0"
                edition = "2015"
                authors = ["mbrubeck@example.com"]

                [dependencies.bar]
                path = "bar"

                [workspace]
            "#,
        )
        .file("src/main.rs", r#"fn main() {}"#)
        .file(
            "bar/Cargo.toml",
            r#"
                [package]
                name = "bar"
                version = "0.5.0"
                edition = "2015"
                authors = ["mbrubeck@example.com"]

                [dev-dependencies.baz]
                path = "../baz"
            "#,
        )
        .file(
            "bar/src/lib.rs",
            r#"
                pub fn init() {}

                #[cfg(test)]

                #[test]
                fn test() {
                    extern crate baz;
                    baz::do_stuff();
                }
            "#,
        )
        .file("baz/Cargo.toml", &basic_manifest("baz", "0.5.0"))
        .file("baz/src/lib.rs", r#"pub fn do_stuff() {}"#);
    let p = p.build();

    p.cargo("test -p bar").run();
}

#[cargo_test]
fn error_if_parent_cargo_toml_is_invalid() {
    let p = project()
        .file("Cargo.toml", "Totally not a TOML file")
        .file("bar/Cargo.toml", &basic_manifest("bar", "0.1.0"))
        .file("bar/src/main.rs", "fn main() {}");
    let p = p.build();

    p.cargo("check")
        .cwd("bar")
        .with_status(101)
        .with_stderr_data(str![[r#"
[ERROR] key with no value, expected `=`
 --> ../Cargo.toml:1:9
  |
1 | Totally not a TOML file
  |         ^
[ERROR] failed searching for potential workspace
package manifest: `[ROOT]/foo/bar/Cargo.toml`
invalid potential workspace manifest: `[ROOT]/foo/Cargo.toml`

[HELP] to avoid searching for a non-existent workspace, add `[workspace]` to the package manifest

"#]])
        .run();
}

#[cargo_test]
fn relative_path_for_member_works() {
    let p = project()
        .file(
            "foo/Cargo.toml",
            r#"
                [package]
                name = "foo"
                version = "0.1.0"
                edition = "2015"
                authors = []

                [workspace]
                members = ["../bar"]
            "#,
        )
        .file("foo/src/main.rs", "fn main() {}")
        .file(
            "bar/Cargo.toml",
            r#"
                [package]
                name = "bar"
                version = "0.1.0"
                edition = "2015"
                authors = []
                workspace = "../foo"
            "#,
        )
        .file("bar/src/main.rs", "fn main() {}");
    let p = p.build();

    p.cargo("check").cwd("foo").run();
    p.cargo("check").cwd("bar").run();
}

#[cargo_test]
fn relative_path_for_root_works() {
    let p = project()
        .file(
            "Cargo.toml",
            r#"
                [package]
                name = "foo"
                version = "0.1.0"
                edition = "2015"
                authors = []

                [workspace]

                [dependencies]
                subproj = { path = "./subproj" }
            "#,
        )
        .file("src/main.rs", "fn main() {}")
        .file("subproj/Cargo.toml", &basic_manifest("subproj", "0.1.0"))
        .file("subproj/src/main.rs", "fn main() {}");
    let p = p.build();

    p.cargo("check --manifest-path ./Cargo.toml").run();

    p.cargo("check --manifest-path ../Cargo.toml")
        .cwd("subproj")
        .run();
}

#[cargo_test]
fn path_dep_outside_workspace_is_not_member() {
    let p = project()
        .no_manifest()
        .file(
            "ws/Cargo.toml",
            r#"
                [package]
                name = "ws"
                version = "0.1.0"
                edition = "2015"
                authors = []

                [dependencies]
                foo = { path = "../foo" }

                [workspace]
            "#,
        )
        .file("ws/src/lib.rs", "extern crate foo;")
        .file("foo/Cargo.toml", &basic_manifest("foo", "0.1.0"))
        .file("foo/src/lib.rs", "");
    let p = p.build();

    p.cargo("check").cwd("ws").run();
}

#[cargo_test]
fn test_in_and_out_of_workspace() {
    let p = project()
        .no_manifest()
        .file(
            "ws/Cargo.toml",
            r#"
                [package]
                name = "ws"
                version = "0.1.0"
                edition = "2015"
                authors = []

                [dependencies]
                foo = { path = "../foo" }

                [workspace]
                members = [ "../bar" ]
            "#,
        )
        .file("ws/src/lib.rs", "extern crate foo; pub fn f() { foo::f() }")
        .file(
            "foo/Cargo.toml",
            r#"
                [package]
                name = "foo"
                version = "0.1.0"
                edition = "2015"
                authors = []

                [dependencies]
                bar = { path = "../bar" }
            "#,
        )
        .file(
            "foo/src/lib.rs",
            "extern crate bar; pub fn f() { bar::f() }",
        )
        .file(
            "bar/Cargo.toml",
            r#"
                [package]
                workspace = "../ws"
                name = "bar"
                version = "0.1.0"
                edition = "2015"
                authors = []
            "#,
        )
        .file("bar/src/lib.rs", "pub fn f() { }");
    let p = p.build();

    p.cargo("check").cwd("ws").run();

    assert!(p.root().join("ws/Cargo.lock").is_file());
    assert!(p.root().join("ws/target").is_dir());
    assert!(!p.root().join("foo/Cargo.lock").is_file());
    assert!(!p.root().join("foo/target").is_dir());
    assert!(!p.root().join("bar/Cargo.lock").is_file());
    assert!(!p.root().join("bar/target").is_dir());

    p.cargo("check").cwd("foo").run();
    assert!(p.root().join("foo/Cargo.lock").is_file());
    assert!(p.root().join("foo/target").is_dir());
    assert!(!p.root().join("bar/Cargo.lock").is_file());
    assert!(!p.root().join("bar/target").is_dir());
}

#[cargo_test]
fn test_path_dependency_under_member() {
    let p = project()
        .file(
            "ws/Cargo.toml",
            r#"
                [package]
                name = "ws"
                version = "0.1.0"
                edition = "2015"
                authors = []

                [dependencies]
                foo = { path = "../foo" }

                [workspace]
            "#,
        )
        .file("ws/src/lib.rs", "extern crate foo; pub fn f() { foo::f() }")
        .file(
            "foo/Cargo.toml",
            r#"
                [package]
                workspace = "../ws"
                name = "foo"
                version = "0.1.0"
                edition = "2015"
                authors = []

                [dependencies]
                bar = { path = "./bar" }
            "#,
        )
        .file(
            "foo/src/lib.rs",
            "extern crate bar; pub fn f() { bar::f() }",
        )
        .file("foo/bar/Cargo.toml", &basic_manifest("bar", "0.1.0"))
        .file("foo/bar/src/lib.rs", "pub fn f() { }");
    let p = p.build();

    p.cargo("check").cwd("ws").run();

    assert!(!p.root().join("foo/bar/Cargo.lock").is_file());
    assert!(!p.root().join("foo/bar/target").is_dir());

    p.cargo("check").cwd("foo/bar").run();

    assert!(!p.root().join("foo/bar/Cargo.lock").is_file());
    assert!(!p.root().join("foo/bar/target").is_dir());
}

#[cargo_test]
fn excluded_simple() {
    let p = project()
        .file(
            "Cargo.toml",
            r#"
                [package]
                name = "ws"
                version = "0.1.0"
                edition = "2015"
                authors = []

                [workspace]
                exclude = ["foo"]
            "#,
        )
        .file("src/lib.rs", "")
        .file("foo/Cargo.toml", &basic_manifest("foo", "0.1.0"))
        .file("foo/src/lib.rs", "");
    let p = p.build();

    p.cargo("check").run();
    assert!(p.root().join("target").is_dir());
    p.cargo("check").cwd("foo").run();
    assert!(p.root().join("foo/target").is_dir());
}

#[cargo_test]
fn exclude_members_preferred() {
    let p = project()
        .file(
            "Cargo.toml",
            r#"
                [package]
                name = "ws"
                version = "0.1.0"
                edition = "2015"
                authors = []

                [workspace]
                members = ["foo/bar"]
                exclude = ["foo"]
            "#,
        )
        .file("src/lib.rs", "")
        .file("foo/Cargo.toml", &basic_manifest("foo", "0.1.0"))
        .file("foo/src/lib.rs", "")
        .file("foo/bar/Cargo.toml", &basic_manifest("bar", "0.1.0"))
        .file("foo/bar/src/lib.rs", "");
    let p = p.build();

    p.cargo("check").run();
    assert!(p.root().join("target").is_dir());
    p.cargo("check").cwd("foo").run();
    assert!(p.root().join("foo/target").is_dir());
    p.cargo("check").cwd("foo/bar").run();
    assert!(!p.root().join("foo/bar/target").is_dir());
}

#[cargo_test]
fn exclude_but_also_depend() {
    let p = project()
        .file(
            "Cargo.toml",
            r#"
                [package]
                name = "ws"
                version = "0.1.0"
                edition = "2015"
                authors = []

                [dependencies]
                bar = { path = "foo/bar" }

                [workspace]
                exclude = ["foo"]
            "#,
        )
        .file("src/lib.rs", "")
        .file("foo/Cargo.toml", &basic_manifest("foo", "0.1.0"))
        .file("foo/src/lib.rs", "")
        .file("foo/bar/Cargo.toml", &basic_manifest("bar", "0.1.0"))
        .file("foo/bar/src/lib.rs", "");
    let p = p.build();

    p.cargo("check").run();
    assert!(p.root().join("target").is_dir());
    p.cargo("check").cwd("foo").run();
    assert!(p.root().join("foo/target").is_dir());
    p.cargo("check").cwd("foo/bar").run();
    assert!(p.root().join("foo/bar/target").is_dir());
}

#[cargo_test]
fn excluded_default_members_still_must_be_members() {
    let p = project()
        .file(
            "Cargo.toml",
            r#"
                [workspace]
                members = ["foo"]
                default-members = ["foo", "bar"]
                exclude = ["bar"]
            "#,
        )
        .file("foo/Cargo.toml", &basic_manifest("foo", "0.1.0"))
        .file("foo/src/lib.rs", "")
        .file("bar/something.txt", "");
    let p = p.build();
    p.cargo("check")
        .with_status(101)
        .with_stderr_data(str![[r#"
[ERROR] package `[ROOT]/foo/bar` is listed in default-members but is not a member
for workspace at `[ROOT]/foo/Cargo.toml`.

"#]])
        .run();
}

#[cargo_test]
fn excluded_default_members_crate_glob() {
    let p = project()
        .file(
            "Cargo.toml",
            r#"
                [workspace]
                members = ["foo", "bar/*"]
                default-members = ["bar/*"]
                exclude = ["bar/quux"]
            "#,
        )
        .file("foo/Cargo.toml", &basic_manifest("foo", "0.1.0"))
        .file("foo/src/main.rs", "fn main() {}")
        .file("bar/baz/Cargo.toml", &basic_manifest("baz", "0.1.0"))
        .file("bar/baz/src/main.rs", "fn main() {}")
        .file("bar/quux/Cargo.toml", &basic_manifest("quux", "0.1.0"))
        .file("bar/quux/src/main.rs", "fn main() {}");

    let p = p.build();
    p.cargo("build").run();

    assert!(p.root().join("target").is_dir());
    assert!(!p.bin("foo").is_file());
    assert!(p.bin("baz").is_file());
    assert!(!p.bin("quux").exists());

    p.cargo("build --workspace").run();
    assert!(p.root().join("target").is_dir());
    assert!(p.bin("foo").is_file());
    assert!(!p.bin("quux").exists());

    p.cargo("build").cwd("bar/quux").run();
    assert!(p.root().join("bar/quux/target").is_dir());
}

#[cargo_test]
fn excluded_default_members_not_crate_glob() {
    let p = project()
        .file(
            "Cargo.toml",
            r#"
                [workspace]
                members = ["foo", "bar/*"]
                default-members = ["bar/*"]
                exclude = ["bar/docs"]
            "#,
        )
        .file("foo/Cargo.toml", &basic_manifest("foo", "0.1.0"))
        .file("foo/src/main.rs", "fn main() {}")
        .file("bar/baz/Cargo.toml", &basic_manifest("baz", "0.1.0"))
        .file("bar/baz/src/main.rs", "fn main() {}")
        .file("bar/docs/readme.txt", "This folder is not a crate!");

    let p = p.build();
    p.cargo("build").run();

    assert!(!p.bin("foo").is_file());
    assert!(p.bin("baz").is_file());
    p.cargo("build --workspace").run();
    assert!(p.bin("foo").is_file());
}

#[cargo_test]
fn glob_syntax() {
    let p = project()
        .file(
            "Cargo.toml",
            r#"
                [package]
                name = "foo"
                version = "0.1.0"
                edition = "2015"
                authors = []

                [workspace]
                members = ["crates/*"]
                exclude = ["crates/qux"]
            "#,
        )
        .file("src/main.rs", "fn main() {}")
        .file(
            "crates/bar/Cargo.toml",
            r#"
                [package]
                name = "bar"
                version = "0.1.0"
                edition = "2015"
                authors = []
                workspace = "../.."
            "#,
        )
        .file("crates/bar/src/main.rs", "fn main() {}")
        .file(
            "crates/baz/Cargo.toml",
            r#"
                [package]
                name = "baz"
                version = "0.1.0"
                edition = "2015"
                authors = []
                workspace = "../.."
            "#,
        )
        .file("crates/baz/src/main.rs", "fn main() {}")
        .file(
            "crates/qux/Cargo.toml",
            r#"
                [package]
                name = "qux"
                version = "0.1.0"
                edition = "2015"
                authors = []
            "#,
        )
        .file("crates/qux/src/main.rs", "fn main() {}");
    let p = p.build();

    p.cargo("build").run();
    assert!(p.bin("foo").is_file());
    assert!(!p.bin("bar").is_file());
    assert!(!p.bin("baz").is_file());

    p.cargo("build").cwd("crates/bar").run();
    assert!(p.bin("foo").is_file());
    assert!(p.bin("bar").is_file());

    p.cargo("build").cwd("crates/baz").run();
    assert!(p.bin("foo").is_file());
    assert!(p.bin("baz").is_file());

    p.cargo("build").cwd("crates/qux").run();
    assert!(!p.bin("qux").is_file());

    assert!(p.root().join("Cargo.lock").is_file());
    assert!(!p.root().join("crates/bar/Cargo.lock").is_file());
    assert!(!p.root().join("crates/baz/Cargo.lock").is_file());
    assert!(p.root().join("crates/qux/Cargo.lock").is_file());
}

/*FIXME: This fails because of how workspace.exclude and workspace.members are working.
#[cargo_test]
fn glob_syntax_2() {
    let p = project()
        .file("Cargo.toml", r#"
            [package]
            name = "foo"
            version = "0.1.0"
            edition = "2015"
            authors = []

            [workspace]
            members = ["crates/b*"]
            exclude = ["crates/q*"]
        "#)
        .file("src/main.rs", "fn main() {}")
        .file("crates/bar/Cargo.toml", r#"
            [package]
            name = "bar"
            version = "0.1.0"
            edition = "2015"
            authors = []
            workspace = "../.."
        "#)
        .file("crates/bar/src/main.rs", "fn main() {}")
        .file("crates/baz/Cargo.toml", r#"
            [package]
            name = "baz"
            version = "0.1.0"
            edition = "2015"
            authors = []
            workspace = "../.."
        "#)
        .file("crates/baz/src/main.rs", "fn main() {}")
        .file("crates/qux/Cargo.toml", r#"
            [package]
            name = "qux"
            version = "0.1.0"
            edition = "2015"
            authors = []
        "#)
        .file("crates/qux/src/main.rs", "fn main() {}");
    p.build();

    p.cargo("build").run();
    assert!(p.bin("foo").is_file());
    assert!(!p.bin("bar").is_file());
    assert!(!p.bin("baz").is_file());

    p.cargo("build").cwd("crates/bar").run();
    assert!(p.bin("foo").is_file());
    assert!(p.bin("bar").is_file());

    p.cargo("build").cwd("crates/baz").run();
    assert!(p.bin("foo").is_file());
    assert!(p.bin("baz").is_file());

    p.cargo("build").cwd("crates/qux").run();
    assert!(!p.bin("qux").is_file());

    assert!(p.root().join("Cargo.lock").is_file());
    assert!(!p.root().join("crates/bar/Cargo.lock").is_file());
    assert!(!p.root().join("crates/baz/Cargo.lock").is_file());
    assert!(p.root().join("crates/qux/Cargo.lock").is_file());
}
*/

#[cargo_test]
fn glob_syntax_invalid_members() {
    let p = project()
        .file(
            "Cargo.toml",
            r#"
                [package]
                name = "foo"
                version = "0.1.0"
                edition = "2015"
                authors = []

                [workspace]
                members = ["crates/*"]
            "#,
        )
        .file("src/main.rs", "fn main() {}")
        .file("crates/bar/src/main.rs", "fn main() {}");
    let p = p.build();

    p.cargo("check")
        .with_status(101)
        .with_stderr_data(str![[r#"
[ERROR] failed to load manifest for workspace member `[ROOT]/foo/crates/bar`
referenced via `crates/*` by workspace at `[ROOT]/foo/Cargo.toml`

Caused by:
  failed to read `[ROOT]/foo/crates/bar/Cargo.toml`

Caused by:
  [NOT_FOUND]

"#]])
        .run();
}

/// This is a freshness test for feature use with workspaces.
///
/// `feat_lib` is used by `caller1` and `caller2`, but with different features enabled.
/// This test ensures that alternating building `caller1`, `caller2` doesn't force
/// recompile of `feat_lib`.
///
/// Ideally, once we solve rust-lang/cargo#3620, then a single Cargo build at the top level
/// will be enough.
#[cargo_test]
fn dep_used_with_separate_features() {
    let p = project()
        .file(
            "Cargo.toml",
            r#"
                [workspace]
                members = ["feat_lib", "caller1", "caller2"]
            "#,
        )
        .file(
            "feat_lib/Cargo.toml",
            r#"
                [package]
                name = "feat_lib"
                version = "0.1.0"
                edition = "2015"
                authors = []

                [features]
                myfeature = []

                [lints.cargo]
                default = "allow"
            "#,
        )
        .file("feat_lib/src/lib.rs", "")
        .file(
            "caller1/Cargo.toml",
            r#"
                [package]
                name = "caller1"
                version = "0.1.0"
                edition = "2015"
                authors = []

                [dependencies]
                feat_lib = { path = "../feat_lib" }

                [lints.cargo]
                default = "allow"
            "#,
        )
        .file("caller1/src/main.rs", "fn main() {}")
        .file("caller1/src/lib.rs", "")
        .file(
            "caller2/Cargo.toml",
            r#"
                [package]
                name = "caller2"
                version = "0.1.0"
                edition = "2015"
                authors = []

                [dependencies]
                feat_lib = { path = "../feat_lib", features = ["myfeature"] }
                caller1 = { path = "../caller1" }

                [lints.cargo]
                default = "allow"
            "#,
        )
        .file("caller2/src/main.rs", "fn main() {}")
        .file("caller2/src/lib.rs", "");
    let p = p.build();

    // Build the entire workspace.
    p.cargo("build --workspace")
        .with_stderr_data(str![[r#"
[COMPILING] feat_lib v0.1.0 ([ROOT]/foo/feat_lib)
[COMPILING] caller1 v0.1.0 ([ROOT]/foo/caller1)
[COMPILING] caller2 v0.1.0 ([ROOT]/foo/caller2)
[FINISHED] `dev` profile [unoptimized + debuginfo] target(s) in [ELAPSED]s

"#]])
        .run();
    assert!(p.bin("caller1").is_file());
    assert!(p.bin("caller2").is_file());

    // Build `caller1`. Should build the dep library. Because the features
    // are different than the full workspace, it rebuilds.
    // Ideally once we solve rust-lang/cargo#3620, then a single Cargo build at the top level
    // will be enough.
    p.cargo("build")
        .cwd("caller1")
        .with_stderr_data(str![[r#"
[COMPILING] feat_lib v0.1.0 ([ROOT]/foo/feat_lib)
[COMPILING] caller1 v0.1.0 ([ROOT]/foo/caller1)
[FINISHED] `dev` profile [unoptimized + debuginfo] target(s) in [ELAPSED]s

"#]])
        .run();

    // Alternate building `caller2`/`caller1` a few times, just to make sure
    // features are being built separately. Should not rebuild anything.
    p.cargo("build")
        .cwd("caller2")
        .with_stderr_data(str![[r#"
[FINISHED] `dev` profile [unoptimized + debuginfo] target(s) in [ELAPSED]s

"#]])
        .run();
    p.cargo("build")
        .cwd("caller1")
        .with_stderr_data(str![[r#"
[FINISHED] `dev` profile [unoptimized + debuginfo] target(s) in [ELAPSED]s

"#]])
        .run();
    p.cargo("build")
        .cwd("caller2")
        .with_stderr_data(str![[r#"
[FINISHED] `dev` profile [unoptimized + debuginfo] target(s) in [ELAPSED]s

"#]])
        .run();
}

#[cargo_test]
fn dont_recurse_out_of_cargo_home() {
    let git_project = git::new("dep", |project| {
        project
            .file("Cargo.toml", &basic_manifest("dep", "0.1.0"))
            .file("src/lib.rs", "")
            .file(
                "build.rs",
                r#"
                    use std::env;
                    use std::path::Path;
                    use std::process::{self, Command};

                    fn main() {
                        let cargo = env::var_os("CARGO").unwrap();
                        let cargo_manifest_dir = env::var_os("CARGO_MANIFEST_DIR").unwrap();
                        let output = Command::new(cargo)
                            .args(&["metadata", "--format-version", "1", "--manifest-path"])
                            .arg(&Path::new(&cargo_manifest_dir).join("Cargo.toml"))
                            .output()
                            .unwrap();
                        if !output.status.success() {
                            eprintln!("{}", String::from_utf8(output.stderr).unwrap());
                            process::exit(1);
                        }
                    }
                "#,
            )
    });
    let p = project()
        .file(
            "Cargo.toml",
            &format!(
                r#"
                    [package]
                    name = "foo"
                    version = "0.1.0"
                    edition = "2015"

                    [dependencies.dep]
                    git = "{}"

                    [workspace]
                "#,
                git_project.url()
            ),
        )
        .file("src/lib.rs", "");
    let p = p.build();

    p.cargo("check")
        .env("CARGO_HOME", p.root().join(".cargo"))
        .run();
}

// FIXME: this fails because of how workspace.exclude and workspace.members are working.
/*
#[cargo_test]
fn include_and_exclude() {
    let p = project()
        .file("Cargo.toml", r#"
            [workspace]
            members = ["foo"]
            exclude = ["foo/bar"]
            "#)
        .file("foo/Cargo.toml", &basic_manifest("foo", "0.1.0"))
        .file("foo/src/lib.rs", "")
        .file("foo/bar/Cargo.toml", &basic_manifest("bar", "0.1.0"))
        .file("foo/bar/src/lib.rs", "");
    p.build();

    p.cargo("build").cwd("foo").run();
    assert!(p.root().join("target").is_dir());
    assert!(!p.root().join("foo/target").is_dir());
    p.cargo("build").cwd("foo/bar").run();
    assert!(p.root().join("foo/bar/target").is_dir());
}
*/

#[cargo_test]
fn cargo_home_at_root_works() {
    let p = project()
        .file(
            "Cargo.toml",
            r#"
                [package]
                name = "foo"
                version = "0.1.0"
                edition = "2015"

                [workspace]
                members = ["a"]
            "#,
        )
        .file("src/lib.rs", "")
        .file("a/Cargo.toml", &basic_manifest("a", "0.1.0"))
        .file("a/src/lib.rs", "");
    let p = p.build();

    p.cargo("check").run();
    p.cargo("check --frozen").env("CARGO_HOME", p.root()).run();
}

#[cargo_test]
fn parent_manifest_error_mentions_workspace_search() {
    ProjectBuilder::new(paths::home())
        .file(
            "Cargo.toml",
            r#"
                [package]
                name = "home-manifest"
                version = "0.1.0"
                authors = []
            "#,
        )
        .build();

    let p = project_in_home("stuff")
        .file("src/main.rs", "fn main() {}")
        .build();

    p.cargo("check")
        .with_status(101)
        .with_stderr_data(str![[r#"
[ERROR] failed searching for potential workspace
package manifest: `[ROOT]/home/stuff/Cargo.toml`
invalid potential workspace manifest: `[ROOT]/home/Cargo.toml`

[HELP] to avoid searching for a non-existent workspace, add `[workspace]` to the package manifest

Caused by:
  failed to parse manifest at `[ROOT]/home/Cargo.toml`

Caused by:
  no targets specified in the manifest
  either src/lib.rs, src/main.rs, a [lib] section, or [[bin]] section must be present

"#]])
        .run();
}

#[cargo_test]
fn relative_rustc() {
    let p = project()
        .file(
            "src/main.rs",
            r#"
                use std::process::Command;
                use std::env;

                fn main() {
                    let mut cmd = Command::new("rustc");
                    for arg in env::args_os().skip(1) {
                        cmd.arg(arg);
                    }
                    std::process::exit(cmd.status().unwrap().code().unwrap());
                }
            "#,
        )
        .build();
    p.cargo("build").run();

    let src = p
        .root()
        .join("target/debug/foo")
        .with_extension(env::consts::EXE_EXTENSION);

    Package::new("a", "0.1.0").publish();

    let p = project()
        .at("lib")
        .file(
            "Cargo.toml",
            r#"
                [package]
                name = "lib"
                version = "0.1.0"
                edition = "2015"

                [dependencies]
                a = "0.1"
            "#,
        )
        .file("src/lib.rs", "")
        .build();

    fs::copy(&src, p.root().join(src.file_name().unwrap())).unwrap();

    let file = format!("./foo{}", env::consts::EXE_SUFFIX);
    p.cargo("build").env("RUSTC", &file).run();
}

#[cargo_test]
fn ws_rustc_err() {
    let p = project()
        .file(
            "Cargo.toml",
            r#"
                [workspace]
                members = ["a"]
            "#,
        )
        .file("a/Cargo.toml", &basic_lib_manifest("a"))
        .file("a/src/lib.rs", "")
        .build();

    p.cargo("rustc")
        .with_status(101)
        .with_stderr_data(str![[r#"
[ERROR] manifest path `[ROOT]/foo/Cargo.toml` is a virtual manifest, but this command requires running against an actual package in this workspace

"#]])
        .run();

    p.cargo("rustdoc")
        .with_status(101)
        .with_stderr_data(str![[r#"
[ERROR] manifest path `[ROOT]/foo/Cargo.toml` is a virtual manifest, but this command requires running against an actual package in this workspace

"#]])
        .run();
}

#[cargo_test]
fn ws_err_unused() {
    for table in &[
        "[lib]",
        "[[bin]]",
        "[[example]]",
        "[[test]]",
        "[[bench]]",
        "[dependencies]",
        "[dev-dependencies]",
        "[build-dependencies]",
        "[features]",
        "[target]",
        "[badges]",
    ] {
        let key = table.trim_start_matches('[').trim_end_matches(']');
        let p = project()
            .file(
                "Cargo.toml",
                &format!(
                    r#"
                    [workspace]
                    members = ["a"]

                    {table}
                    "#,
                ),
            )
            .file("a/Cargo.toml", &basic_lib_manifest("a"))
            .file("a/src/lib.rs", "")
            .build();
        p.cargo("check")
            .with_status(101)
            .with_stderr_data(&format!(
                "\
[ERROR] failed to parse manifest at `[..]/foo/Cargo.toml`

Caused by:
  this virtual manifest specifies a `{key}` section, which is not allowed
",
            ))
            .run();
    }
}

#[cargo_test]
fn ws_err_unused_similar_suggest() {
    let cases: &[(&str, &str)] = &[
        (
            "[lints]",
            "[HELP] a similar field exists: `[workspace.lints]`",
        ),
        (
            "[lints.rust]",
            "[HELP] a similar field exists: `[workspace.lints]`",
        ),
        (
            "[lints.clippy]",
            "[HELP] a similar field exists: `[workspace.lints]`",
        ),
    ];
    for (table, suggestion) in cases {
        let key = table.trim_start_matches('[').trim_end_matches(']');
        let key = key.split_once('.').map(|p| p.0).unwrap_or(key);
        let p = project()
            .file(
                "Cargo.toml",
                &format!(
                    r#"
                    [workspace]
                    members = ["a"]

                    {table}
                    "#,
                ),
            )
            .file("a/Cargo.toml", &basic_lib_manifest("a"))
            .file("a/src/lib.rs", "")
            .build();
        p.cargo("check")
            .with_status(101)
            .with_stderr_data(&format!(
                "\
[ERROR] failed to parse manifest at `[..]/foo/Cargo.toml`

Caused by:
  this virtual manifest specifies a `{key}` section, which is not allowed
  {suggestion}
",
            ))
            .run();
    }
}

#[cargo_test]
fn ws_warn_unused() {
    for (key, name) in &[
        ("[profile.dev]\nopt-level = 1", "profiles"),
        ("[replace]\n\"bar:0.1.0\" = { path = \"bar\" }", "replace"),
        ("[patch.crates-io]\nbar = { path = \"bar\" }", "patch"),
    ] {
        let p = project()
            .file(
                "Cargo.toml",
                r#"
                [workspace]
                members = ["a"]
                "#,
            )
            .file(
                "a/Cargo.toml",
                &format!(
                    r#"
                    [package]
                    name = "a"
                    version = "0.1.0"
                    edition = "2015"

                    {}
                    "#,
                    key
                ),
            )
            .file("a/src/lib.rs", "")
            .build();
        p.cargo("check")
            .with_stderr_data(&format!(
                "\
[WARNING] {} for the non root package will be ignored, specify {} at the workspace root:
package:   [ROOT]/foo/a/Cargo.toml
workspace: [ROOT]/foo/Cargo.toml
[CHECKING] a v0.1.0 ([ROOT]/foo/a)
[FINISHED] `dev` profile [unoptimized + debuginfo] target(s) in [ELAPSED]s
",
                name, name
            ))
            .run();
    }
}

#[cargo_test]
fn ws_warn_path() {
    // Warnings include path to manifest.
    let p = project()
        .file(
            "Cargo.toml",
            r#"
            [workspace]
            members = ["a"]
            "#,
        )
        .file(
            "a/Cargo.toml",
            r#"
            cargo-features = ["edition"]
            [package]
            name = "foo"
            version = "0.1.0"
            edition = "2015"
            "#,
        )
        .file("a/src/lib.rs", "")
        .build();

    p.cargo("check").with_stderr_data(str![[r#"
[WARNING] a/Cargo.toml: the cargo feature `edition` has been stabilized in the 1.31 release and is no longer necessary to be listed in the manifest
  See https://doc.rust-lang.org/cargo/reference/manifest.html#the-edition-field for more information about using this feature.
[WARNING] `foo` (manifest) generated 1 warning
[CHECKING] foo v0.1.0 ([ROOT]/foo/a)
[FINISHED] `dev` profile [unoptimized + debuginfo] target(s) in [ELAPSED]s

"#]]).run();
}

#[cargo_test]
fn invalid_missing() {
    // Make sure errors are not suppressed with -q.
    let p = project()
        .file(
            "Cargo.toml",
            r#"
                [package]
                name = "foo"
                version = "0.1.0"
                edition = "2015"

                [dependencies]
                x = { path = 'x' }
            "#,
        )
        .file("src/lib.rs", "")
        .build();

    p.cargo("check -q")
        .with_status(101)
        .with_stderr_data(str![[r#"
[ERROR] no matching package named `x` found
location searched: [ROOT]/foo/x
required by package `foo v0.1.0 ([ROOT]/foo)`

"#]])
        .run();
}

#[cargo_test]
fn member_dep_missing() {
    // Make sure errors are not suppressed with -q.
    let p = project()
        .file(
            "Cargo.toml",
            r#"
                [package]
                name = "foo"
                version = "0.1.0"
                edition = "2015"

                [workspace]
                members = ["bar"]
            "#,
        )
        .file("src/main.rs", "fn main() {}")
        .file(
            "bar/Cargo.toml",
            r#"
                [package]
                name = "bar"
                version = "0.1.0"
                edition = "2015"

                [dependencies]
                baz = { path = "baz" }
            "#,
        )
        .file("bar/src/main.rs", "fn main() {}")
        .build();

    p.cargo("check -q")
        .with_status(101)
        .with_stderr_data(str![[r#"
[ERROR] failed to load manifest for workspace member `[ROOT]/foo/bar`
referenced by workspace at `[ROOT]/foo/Cargo.toml`

Caused by:
  failed to load manifest for dependency `baz`

Caused by:
  failed to read `[ROOT]/foo/bar/baz/Cargo.toml`

Caused by:
  [NOT_FOUND]

"#]])
        .run();
}

#[cargo_test]
fn simple_primary_package_env_var() {
    let is_primary_package = r#"
        #[test]
        fn verify_primary_package() {{
            assert!(option_env!("CARGO_PRIMARY_PACKAGE").is_some());
        }}
    "#;

    let p = project()
        .file(
            "Cargo.toml",
            r#"
                [package]
                name = "foo"
                version = "0.1.0"
                edition = "2015"
                authors = []

                [workspace]
                members = ["bar"]
            "#,
        )
        .file("src/lib.rs", is_primary_package)
        .file(
            "bar/Cargo.toml",
            r#"
                [package]
                name = "bar"
                version = "0.1.0"
                edition = "2015"
                authors = []
                workspace = ".."
            "#,
        )
        .file("bar/src/lib.rs", is_primary_package);
    let p = p.build();

    p.cargo("test").run();

    // Again, this time selecting a specific crate
    p.cargo("clean").run();
    p.cargo("test -p bar").run();

    // Again, this time selecting all crates
    p.cargo("clean").run();
    p.cargo("test --all").run();
}

#[cargo_test]
fn virtual_primary_package_env_var() {
    let is_primary_package = r#"
        #[test]
        fn verify_primary_package() {{
            assert!(option_env!("CARGO_PRIMARY_PACKAGE").is_some());
        }}
    "#;

    let p = project()
        .file(
            "Cargo.toml",
            r#"
                [workspace]
                members = ["foo", "bar"]
            "#,
        )
        .file("foo/Cargo.toml", &basic_manifest("foo", "0.1.0"))
        .file("foo/src/lib.rs", is_primary_package)
        .file("bar/Cargo.toml", &basic_manifest("bar", "0.1.0"))
        .file("bar/src/lib.rs", is_primary_package);
    let p = p.build();

    p.cargo("test").run();

    // Again, this time selecting a specific crate
    p.cargo("clean").run();
    p.cargo("test -p foo").run();
}

#[cargo_test]
fn ensure_correct_workspace_when_nested() {
    let p = project()
        .file(
            "Cargo.toml",
            r#"
                [workspace]

                [package]
                name = "bar"
                version = "0.1.0"
                edition = "2015"
                authors = []
            "#,
        )
        .file("src/lib.rs", "")
        .file(
            "sub/Cargo.toml",
            r#"
                [workspace]
                members = ["foo"]
            "#,
        )
        .file(
            "sub/foo/Cargo.toml",
            r#"
                [package]
                name = "foo"
                version = "0.1.0"
                edition = "2015"
                authors = []

                [dependencies]
                bar = { path = "../.."}
            "#,
        )
        .file("sub/foo/src/main.rs", "fn main() {}");
    let p = p.build();
    p.cargo("tree")
        .cwd("sub/foo")
        .with_stdout_data(str![[r#"
foo v0.1.0 ([ROOT]/foo/sub/foo)
└── bar v0.1.0 ([ROOT]/foo)

"#]])
        .run();
}

#[cargo_test]
fn nonexistence_package_together_with_workspace() {
    let p = project()
        .file(
            "Cargo.toml",
            r#"
            [package]
            name = "foo"
            version = "0.1.0"
            authors = []
            edition = "2021"

            [workspace]
            members = ["baz"]
        "#,
        )
        .file("src/lib.rs", "")
        .file("baz/Cargo.toml", &basic_manifest("baz", "0.1.0"))
        .file("baz/src/lib.rs", "");

    let p = p.build();

    p.cargo("check --package nonexistence --workspace")
        .with_status(101)
        .with_stderr_data(
            str![[r#"
[ERROR] package(s) `nonexistence` not found in workspace `[ROOT]/foo`

"#]]
            .unordered(),
        )
        .run();
    // With pattern *
    p.cargo("check --package nonpattern* --workspace")
        .with_status(101)
        .with_stderr_data(str![[r#"
[ERROR] package pattern(s) `nonpattern*` not found in workspace `[ROOT]/foo`

"#]])
        .run();

    p.cargo("package --package nonexistence --workspace")
        .with_status(101)
        .with_stderr_data(str![[r#"
[ERROR] package(s) `nonexistence` not found in workspace `[ROOT]/foo`

"#]])
        .run();
    // With pattern *
    p.cargo("package --package nonpattern* --workspace")
        .with_status(101)
        .with_stderr_data(str![[r#"
[ERROR] package pattern(s) `nonpattern*` not found in workspace `[ROOT]/foo`

"#]])
        .run();

    p.cargo("publish --dry-run --package nonexistence --workspace")
        .with_status(101)
        .with_stderr_data(str![[r#"
[ERROR] package(s) `nonexistence` not found in workspace `[ROOT]/foo`

"#]])
        .run();
    // With pattern *
    p.cargo("publish --dry-run --package nonpattern* --workspace")
        .with_status(101)
        .with_stderr_data(str![[r#"
[ERROR] package pattern(s) `nonpattern*` not found in workspace `[ROOT]/foo`

"#]])
        .run();

    p.cargo("tree --package nonexistence  --workspace")
        .with_status(101)
        .with_stderr_data(str![[r#"
[ERROR] package(s) `nonexistence` not found in workspace `[ROOT]/foo`

"#]])
        .run();
    // With pattern *
    p.cargo("tree --package nonpattern*  --workspace")
        .with_status(101)
        .with_stderr_data(str![[r#"
[ERROR] package pattern(s) `nonpattern*` not found in workspace `[ROOT]/foo`

"#]])
        .run();
}

// A failing case from <https://github.com/rust-lang/cargo/issues/15625>
#[cargo_test]
fn fix_only_check_manifest_path_member() {
    let p = project()
        .file(
            "Cargo.toml",
            r#"
            [workspace]
            members = ["foo", "bar"]
            resolver = "3"
            "#,
        )
        .file(
            "foo/Cargo.toml",
            r#"
            [package]
            name = "foo"
            version = "0.1.0"
            edition = "2021"
            "#,
        )
        .file("foo/src/main.rs", "fn main() {}")
        .file(
            "bar/Cargo.toml",
            r#"
            [package]
            name = "bar"
            version = "0.1.0"
            edition = "2021"
            "#,
        )
        .file("bar/src/main.rs", "fn main() {}")
        .build();

    p.cargo("fix --manifest-path foo/Cargo.toml --allow-no-vcs")
        .with_stderr_data(str![[r#"
[CHECKING] foo v0.1.0 ([ROOT]/foo/foo)
[FINISHED] `dev` profile [unoptimized + debuginfo] target(s) in [ELAPSED]s

"#]])
        .run();
}

#[cargo_test]
fn error_if_member_is_outside_root() {
    // This test ensures that if a member is physically outside the workspace root,
    // we get a helpful error message.
    //
    // Setup:
    // root/Cargo.toml     (workspace, members = [])
    // member/Cargo.toml   (package, workspace = "../root")

    let _root = project()
        .at("root")
        .file(
            "Cargo.toml",
            r#"
                [package]
                name = "root"
                version = "0.1.0"
                edition = "2015"

                [workspace]
                members = []
            "#,
        )
        .file("src/main.rs", "fn main() {}")
        .build();

    let member = project()
        .at("member")
        .file(
            "Cargo.toml",
            r#"
                [package]
                name = "member"
                version = "0.1.0"
                edition = "2015"
                workspace = "../root"
            "#,
        )
        .file("src/main.rs", "fn main() {}")
        .build();

    // The error message should reflect that these paths are unrelated (Old Behavior)
    member.cargo("build")
        .with_status(101)
        .with_stderr_data(str![[r#"
[ERROR] current package believes it's in a workspace when it's not:
current:   [ROOT]/member/Cargo.toml
workspace: [ROOT]/root/Cargo.toml

this may be fixable by adding `../member` to the `workspace.members` array of the manifest located at: [ROOT]/root/Cargo.toml
Alternatively, to keep it out of the workspace, add the package to the `workspace.exclude` array, or add an empty `[workspace]` table to the package's manifest.

"#]])
        .run();
}

#[cargo_test]
fn error_if_manifest_path_is_relative() {
    // This test simulates running cargo usage with a relative --manifest-path
    // that includes `..` to verify normalization and suggestions.
    //
    // Directory structure:
    // root/Cargo.toml
    // root/subdir/
    // outside/Cargo.toml  (workspace = "../root")

    let root = project()
        .at("root")
        .file(
            "Cargo.toml",
            r#"
                [package]
                name = "root"
                version = "0.1.0"
                edition = "2015"

                [workspace]
                members = []
            "#,
        )
        .file("src/main.rs", "fn main() {}")
        .file("subdir/file", "")
        .build();

    let _outside = project()
        .at("outside")
        .file(
            "Cargo.toml",
            r#"
                [package]
                name = "outside"
                version = "0.1.0"
                edition = "2015"
                workspace = "../root"
            "#,
        )
        .file("src/main.rs", "fn main() {}")
        .build();

    // Run from `root/subdir` pointing to `../../outside/Cargo.toml`
    // The workspace root is at `root`.
    // The package is at `outside`.
    // Relative path from root to outside is `../outside`.

    // We execute inside `root`, but targeting the outside package.
    root.cargo("build")
        .cwd(root.root().join("subdir"))
        .arg("-v")
        .arg("--manifest-path")
        .arg("../../outside/Cargo.toml")
        .with_status(101)
        .with_stderr_data(str![[r#"
[ERROR] current package believes it's in a workspace when it's not:
current:   [ROOT]/outside/Cargo.toml
workspace: [ROOT]/root/Cargo.toml

this may be fixable by adding `../outside` to the `workspace.members` array of the manifest located at: [ROOT]/root/Cargo.toml
Alternatively, to keep it out of the workspace, add the package to the `workspace.exclude` array, or add an empty `[workspace]` table to the package's manifest.

"#]])
        .run();
}

const WORKSPACE_RESOLVE_CACHE_HIT: &str = "[..]reusing the cached workspace resolution[..]";

fn workspace_resolve_cache_project() -> cargo_test_support::Project {
    project()
        .file(
            "Cargo.toml",
            r#"
                [workspace]
                resolver = "2"
                members = ["selected", "other"]
                exclude = ["external"]
            "#,
        )
        .file(
            "selected/Cargo.toml",
            r#"
                [package]
                name = "selected"
                version = "0.1.0"
                edition = "2021"

                [dependencies]
                external = { path = "../external" }
            "#,
        )
        .file("selected/src/lib.rs", "")
        .file("other/Cargo.toml", &basic_manifest("other", "0.1.0"))
        .file("other/src/lib.rs", "")
        .file("external/Cargo.toml", &basic_manifest("external", "0.1.0"))
        .file("external/src/lib.rs", "")
        .build()
}

fn workspace_resolve_cache_command(
    project: &cargo_test_support::Project,
    arguments: &str,
) -> cargo_test_support::Execs {
    let mut command = project.cargo(arguments);
    command
        .env("CARGO_EXPERIMENTAL_RESOLVE_CACHE", "1")
        .env("CARGO_LOG", "cargo::ops::resolve=debug");
    command
}

/// Keep the signing key under trusted ancestors even if the target tree is group-writable.
#[cfg(unix)]
fn private_selection_home() -> tempfile::TempDir {
    use std::os::unix::fs::{PermissionsExt as _, symlink};

    let home = tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in("/tmp")
        .unwrap();
    symlink(home.path(), paths::cargo_home()).unwrap();
    home
}

#[cfg(unix)]
#[cargo_test]
fn published_registry_manifest_rechecks_bytes_and_target_discovery() {
    let _home = private_selection_home();
    let wrapper = crate::rustflags::ohm_defaults_wrapper();
    let manifest = r#"
        [package]
        name = "published"
        version = "1.0.0"
        edition = "2024"
        build = false
        readme = false
        autolib = false
        autobins = false
        autotests = false
        autoexamples = false
        autobenches = false

        [package.metadata]
        marker = "one"

        [lib]
        name = "published"
        path = "src/lib.rs"
    "#;
    Package::new("published", "1.0.0")
        .file("Cargo.toml", manifest)
        .file("src/lib.rs", "")
        .file("src/alt.rs", "")
        .publish();
    let app = project()
        .file(
            "Cargo.toml",
            &format!(
                "{}\n[dependencies]\npublished = '1'",
                basic_manifest("app", "0.1.0")
            ),
        )
        .file("src/lib.rs", "")
        .build();
    let package = |expect_hit: bool| {
        let output = app
            .cargo("-Zohm-defaults=yes metadata --format-version=1")
            .masquerade_as_nightly_cargo(&["ohm-defaults"])
            .env("RUSTC_WRAPPER", &wrapper)
            .env("OHM_DEFAULTS_LOG", app.root().join("compiler.log"))
            .env("CARGO_LOG", "cargo::workspace::manifest::packed=trace")
            .exec_with_output()
            .unwrap();
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert_eq!(
            stderr.contains("reusing published registry manifest for published"),
            expect_hit,
            "{stderr}"
        );
        let metadata: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        metadata["packages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|pkg| pkg["name"] == "published")
            .unwrap()
            .clone()
    };

    let first = package(false);
    assert_eq!(package(true), first);
    let path = std::path::Path::new(first["manifest_path"].as_str().unwrap());
    // Same package ID, path and file length, different build input.
    let edited = manifest.replace("one", "two").replace("lib.rs", "alt.rs");
    fs::write(path, &edited).unwrap();
    let second = package(false);
    assert_eq!(second["metadata"]["marker"], "two");
    assert!(
        second["targets"][0]["src_path"]
            .as_str()
            .unwrap()
            .ends_with("/src/alt.rs")
    );
    assert_eq!(package(true), second);

    // Discovery must continue even with identical manifest bytes.
    fs::write(path, edited.replace("autobins = false", "autobins = true")).unwrap();
    assert_eq!(package(false)["targets"].as_array().unwrap().len(), 1);
    fs::write(path.with_file_name("src").join("main.rs"), "fn main() {}").unwrap();
    assert_eq!(package(false)["targets"].as_array().unwrap().len(), 2);
}

#[cfg(unix)]
#[cargo_test]
fn selected_resolution_tracks_member_specific_feature_requests() {
    let _home = private_selection_home();
    let project = project()
        .file(
            "Cargo.toml",
            "[workspace]\nresolver = '1'\nmembers = ['app', 'dep']",
        )
        .file(
            "app/Cargo.toml",
            r#"
                [package]
                name = "app"
                version = "0.1.0"
                edition = "2018"

                [dependencies]
                dep = { path = "../dep", optional = true }

                [features]
                default = ["dep"]
            "#,
        )
        .file("app/src/lib.rs", "#[cfg(feature = \"dep\")] pub use dep;")
        .file("dep/Cargo.toml", &basic_manifest("dep", "0.1.0"))
        .file("dep/src/lib.rs", "")
        .build();

    let check = |member| {
        workspace_resolve_cache_command(
            &project,
            &format!("check --workspace --no-default-features --manifest-path {member}/Cargo.toml"),
        )
    };
    check("app").run();
    check("app").run();
    check("app")
        .with_stderr_contains("[..]reusing locked package selection[..]")
        .run();
    // With resolver 1 the flag now disables dep's defaults, so app needs its dep edge.
    check("dep").run();
}

#[cfg(unix)]
#[cargo_test]
fn selected_resolution_reuses_locked_git_patches_including_aliases() {
    let _home = private_selection_home();
    Package::new("dep", "1.0.0").publish();
    let patch = git::repo(&paths::root().join("patch"))
        .file("Cargo.toml", &basic_manifest("dep", "1.0.0"))
        .file("src/lib.rs", "pub fn git_only() {}")
        .build();
    let member =
        |name, deps: &str| format!("{}\n[dependencies]\n{deps}", basic_manifest(name, "0.1.0"));
    let project = project()
        .file(
            "Cargo.toml",
            &format!(
                r#"
                [workspace]
                resolver = "2"
                members = ["plain", "direct", "optional", "indirect", "renamed"]
                [patch.crates-io]
                git-dep = {{ package = "dep", git = "{}" }}
                "#,
                patch.url()
            ),
        )
        .file("plain/Cargo.toml", &basic_manifest("plain", "0.1.0"))
        .file("plain/src/lib.rs", "")
        .file("direct/Cargo.toml", &member("direct", "dep = '1'"))
        .file(
            "direct/src/lib.rs",
            "extern crate dep; pub use dep::git_only;",
        )
        .file(
            "optional/Cargo.toml",
            &member(
                "optional",
                "alias = { package = 'dep', version = '1', optional = true }",
            ),
        )
        .file("optional/src/lib.rs", "")
        .file(
            "indirect/Cargo.toml",
            &member("indirect", "optional = { path = '../optional' }"),
        )
        .file("indirect/src/lib.rs", "")
        .file(
            "renamed/Cargo.toml",
            &member("renamed", "alias = { package = 'dep', version = '1' }"),
        )
        .file(
            "renamed/src/lib.rs",
            "extern crate alias; pub use alias::git_only;",
        )
        .build();

    let check = |name| workspace_resolve_cache_command(&project, &format!("check -p {name}"));
    let hit = "[..]reusing locked package selection[..]";
    check("plain").run();
    check("plain").run();
    check("plain")
        .with_stderr_contains(hit)
        .with_stderr_does_not_contain("[..]was not used in the crate graph[..]")
        .run();
    // The disabled alias leaves no Git package in either the optional or indirect graph.
    for name in ["direct", "optional", "indirect", "renamed"] {
        check(name).run();
        check(name)
            .with_stderr_contains(WORKSPACE_RESOLVE_CACHE_HIT)
            .with_stderr_contains(hit)
            .run();
    }
    // Any of the intervening selections may have evicted the first one.
    check("plain")
        .with_stderr_does_not_contain("[..]was not used in the crate graph[..]")
        .run();
}

#[cfg(unix)]
#[cargo_test]
fn selected_resolution_rechecks_git_revisions_and_feature_requests() {
    let _home = private_selection_home();
    let dep = git::repo(&paths::root().join("moving"))
        .file(
            "Cargo.toml",
            &format!(
                "{}\n[features]\nfast = []",
                basic_manifest("moving", "1.0.0")
            ),
        )
        .file("src/lib.rs", "#[cfg(feature = \"fast\")] pub fn fast() {}")
        .build();
    let project = project()
        .file("Cargo.toml", &format!(
            "{}\n[dependencies]\nalias = {{ package = 'moving', git = '{}' }}\n[features]\nfast = ['alias/fast']",
            basic_manifest("selected", "0.1.0"), dep.url()
        ))
        .file("src/lib.rs", "extern crate alias; #[cfg(feature = \"fast\")] pub use alias::fast;")
        .build();
    project.cargo("generate-lockfile").run();
    let first = project.read_lockfile();
    assert!(first.contains(&dep.revparse_head()));
    let hit = "[..]reusing locked package selection[..]";
    let check = || workspace_resolve_cache_command(&project, "check --locked -p selected");
    check().run();
    check().run();
    check().with_stderr_contains(hit).run();
    check()
        .arg("--features=fast")
        .with_stderr_does_not_contain(hit)
        .run();
    check()
        .arg("--features=fast")
        .with_stderr_contains(hit)
        .run();

    // Advancing the branch doesn't change a locked selection. Updating the
    // lockfile to another revision with the very same name and version does.
    let repo = git2::Repository::open(dep.root()).unwrap();
    fs::write(dep.root().join("src/lib.rs"), "pub fn changed() {}").unwrap();
    git::add(&repo);
    let next = git::commit(&repo);
    check().with_stderr_contains(hit).run();
    assert_eq!(first, project.read_lockfile());
    project.cargo("update -p moving").run();
    let second = project.read_lockfile();
    assert!(second.contains(&next.to_string()));
    project.change_file("src/lib.rs", "extern crate alias; pub use alias::changed;");
    check().with_stderr_does_not_contain(hit).run();
    check().run();
    check().with_stderr_contains(hit).run();
    for _ in 0..3 {
        check()
            .masquerade_as_nightly_cargo(&["prerelease"])
            .arg("-Zprerelease")
            .with_stderr_does_not_contain(hit)
            .run();
    }
    assert_eq!(second, project.read_lockfile());
}

#[cfg(unix)]
#[cargo_test]
fn selected_resolution_validates_git_patch_manifests_and_sources() {
    let _home = private_selection_home();
    Package::new("dep", "1.0.0").publish();
    let patch = |name| {
        git::repo(&paths::root().join(name))
            .file("Cargo.toml", &basic_manifest("dep", "1.0.0"))
            .file("src/lib.rs", &format!("pub fn {name}() {{}}"))
            .build()
    };
    let first = patch("first");
    let other = patch("other");
    let manifest = |url| {
        format!(
            "{}\n[dependencies]\nalias = {{ package = 'dep', version = '1' }}\n[patch.crates-io]\nfix = {{package = 'dep', git = '{url}'}}",
            basic_manifest("selected", "0.1.0")
        )
    };
    let project = project()
        .file("Cargo.toml", &manifest(first.url()))
        .file("src/lib.rs", "extern crate alias; pub use alias::first;")
        .build();
    project.cargo("generate-lockfile").run();
    let hit = "[..]reusing locked package selection[..]";
    let check = || workspace_resolve_cache_command(&project, "check --locked -p selected");
    check().run();
    check().run();
    check().with_stderr_contains(hit).run();
    let locked = project.read_lockfile();

    // These edits affect only the private test checkout. No workspace
    // manifest, revision or lockfile has changed.
    let glob = paths::cargo_home().join("git/checkouts/first-*/*/Cargo.toml");
    let cached = glob::glob(glob.to_str().unwrap())
        .unwrap()
        .next()
        .unwrap()
        .unwrap();
    let original = fs::read_to_string(&cached).unwrap();
    fs::write(&cached, format!("{original}\n[features]\nnew_feature = []")).unwrap();
    check()
        .with_stderr_contains(WORKSPACE_RESOLVE_CACHE_HIT)
        .with_stderr_does_not_contain(hit)
        .run();
    check().with_stderr_contains(hit).run();
    // A new version requires a lockfile update even when the checkout
    // revision is unchanged. A failed check must not prime a new selection.
    fs::write(&cached, basic_manifest("dep", "1.0.1")).unwrap();
    for _ in 0..2 {
        check()
            .with_status(101)
            .with_stderr_contains("[..]cannot update the lock file [..]because --locked[..]")
            .with_stderr_does_not_contain(hit)
            .run();
        assert_eq!(locked, project.read_lockfile());
    }
    fs::write(&cached, original).unwrap();
    check().run();
    assert_eq!(locked, project.read_lockfile());

    // A replacement declaring the identical package/version must win,
    // and --locked must not use the earlier selection to hide the change.
    project.change_file("Cargo.toml", &manifest(other.url()));
    project.change_file("src/lib.rs", "extern crate alias; pub use alias::other;");
    check()
        .with_status(101)
        .with_stderr_does_not_contain(hit)
        .run();
    assert_eq!(locked, project.read_lockfile());
    project.cargo("generate-lockfile").run();
    assert!(project.read_lockfile().contains(&other.revparse_head()));
    check().with_stderr_does_not_contain(hit).run();
    check().run();
    check().with_stderr_contains(hit).run();
}

#[cfg(unix)]
#[cargo_test]
fn selected_resolution_honors_locked_yanked_versions() {
    let _home = private_selection_home();
    Package::new("old", "1.0.0").publish();
    let project = project()
        .file(
            "Cargo.toml",
            &format!(
                "{}\n[dependencies]\nold = '1'\n",
                basic_manifest("selected", "0.1.0")
            ),
        )
        .file("src/lib.rs", "")
        .build();
    project.cargo("generate-lockfile").run();
    fs::remove_file(registry_path().join("3/o/old")).unwrap();
    Package::new("old", "1.0.0").yanked(true).publish();
    project
        .cargo("update")
        .with_status(101)
        .with_stderr_contains("[..]yanked[..]")
        .run();
    let check = || workspace_resolve_cache_command(&project, "check --locked -p selected");
    check().run();
    check().run();
    check()
        .with_stderr_contains("[..]reusing locked package selection[..]")
        .run();
}

#[cfg(unix)]
#[cargo_test]
fn selected_resolution_survives_a_slot_collision() {
    let _home = private_selection_home();
    Package::new("dependency", "1.0.0").publish();
    let project = project()
        .file(
            "Cargo.toml",
            r#"
            [package]
            name = "selected"
            version = "0.1.0"
            edition = "2021"
            [dependencies]
            dependency = "1"
        "#,
        )
        .file("src/lib.rs", "")
        .build();
    let check = || workspace_resolve_cache_command(&project, "check -p selected");
    let hit = "[..]reusing locked package selection[..]";
    check().run();
    check().run();
    check().with_stderr_contains(hit).run();

    let entries = || {
        fs::read_dir(project.root().join("target"))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| {
                path.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with(".cargo-locked-selection-v2-")
            })
            .collect::<Vec<_>>()
    };
    let paths = entries();
    assert_eq!(paths.len(), 1);
    let primary = &paths[0];
    let secret: [u8; 32] =
        fs::read(cargo_test_support::paths::cargo_home().join(".ohm-locked-selection/key-v2"))
            .unwrap()
            .try_into()
            .unwrap();
    let record = fs::read(primary).unwrap();
    let (key, rest) = postcard::take_from_bytes::<u64>(&record[32..]).unwrap();
    // Manufacture a valid competing record with identical low six bits.
    let mut payload = postcard::to_allocvec(&(key ^ 64)).unwrap();
    payload.extend_from_slice(rest);
    let mut competing = blake3::keyed_hash(&secret, &payload).as_bytes().to_vec();
    competing.extend_from_slice(&payload);
    fs::write(primary, &competing).unwrap();

    check().with_stderr_does_not_contain(hit).run();
    check().with_stderr_contains(hit).run();
    assert_eq!(fs::read(primary).unwrap(), competing);
    let paths = entries();
    assert_eq!(paths.len(), 2);
    let alternate = paths.iter().find(|p| *p != primary).unwrap();
    // Authentication and full-key checks still apply in the alternate slot.
    for damaged in [&competing[..], &record[..record.len() - 1]] {
        fs::write(alternate, damaged).unwrap();
        fs::File::open(alternate)
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH)
            .unwrap();
        check().with_stderr_does_not_contain(hit).run();
        check().with_stderr_contains(hit).run();
        assert_eq!(fs::read(primary).unwrap(), competing);
    }
    // When the primary is older, replace it instead of displacing the
    // newer record from a slot that other selections can also use.
    fs::write(alternate, &competing).unwrap();
    fs::File::open(primary)
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH)
        .unwrap();
    check().with_stderr_does_not_contain(hit).run();
    check().with_stderr_contains(hit).run();
    assert_eq!(fs::read(alternate).unwrap(), competing);
}

#[cfg(unix)]
#[cargo_test]
fn selected_resolution_validates_features_and_damaged_cache() {
    let _home = private_selection_home();
    Package::new("dependency", "1.0.0")
        .feature("fast", &[])
        .file("src/lib.rs", "#[cfg(feature = \"fast\")] pub fn fast() {}")
        .publish();
    let project = project()
        .file(
            "Cargo.toml",
            r#"
            [package]
            name = "selected"
            version = "0.1.0"
            edition = "2021"
            [dependencies]
            dependency = "1"
            [features]
            fast = ["dependency/fast"]
        "#,
        )
        .file(
            "src/lib.rs",
            "#[cfg(feature = \"fast\")] pub use dependency::fast;",
        )
        .build();

    let hit = "[..]reusing locked package selection[..]";
    let check = |cmd| workspace_resolve_cache_command(&project, cmd);
    check("check -p selected").run();
    check("check -p selected").run();
    check("check -p selected").with_stderr_contains(hit).run();
    check("check -p selected --features fast")
        .with_stderr_does_not_contain(hit)
        .run();
    check("check -p selected --features fast")
        .with_stderr_contains(hit)
        .run();

    for entry in fs::read_dir(project.root().join("target"))
        .unwrap()
        .flatten()
    {
        if entry
            .file_name()
            .to_string_lossy()
            .starts_with(".cargo-locked-selection-")
        {
            fs::write(entry.path(), b"damaged").unwrap();
        }
    }
    check("check -p selected")
        .with_stderr_does_not_contain(hit)
        .run();
    check("check -p selected").with_stderr_contains(hit).run();

    let secret: [u8; 32] =
        fs::read(cargo_test_support::paths::cargo_home().join(".ohm-locked-selection/key-v2"))
            .unwrap()
            .try_into()
            .unwrap();
    // Keep the genuine selection key and serialize an empty package list and index.
    // A restored target cannot sign its own choices. Even an authenticated record
    // must contain the requested workspace roots.
    for authenticated in [false, true] {
        let mut replaced = 0;
        for entry in fs::read_dir(project.root().join("target"))
            .unwrap()
            .flatten()
        {
            if !entry
                .file_name()
                .to_string_lossy()
                .starts_with(".cargo-locked-selection-v2-")
            {
                continue;
            }
            let saved = fs::read(entry.path()).unwrap();
            let Some((tag, body)) = saved.split_at_checked(32) else {
                continue;
            };
            if tag != blake3::keyed_hash(&secret, body).as_bytes() {
                continue;
            }
            let (key, _) = postcard::take_from_bytes::<u64>(body).unwrap();
            let empty = postcard::to_allocvec(&(
                key,
                Vec::<()>::new(),
                std::collections::BTreeMap::<u8, u8>::new(),
            ))
            .unwrap();
            let digest = if authenticated {
                blake3::keyed_hash(&secret, &empty)
            } else {
                blake3::hash(&empty)
            };
            let mut record = digest.as_bytes().to_vec();
            record.extend_from_slice(&empty);
            fs::write(entry.path(), record).unwrap();
            replaced += 1;
        }
        assert!(replaced > 0);
        check("check -p selected")
            .with_stderr_does_not_contain(hit)
            .run();
        check("check -p selected").with_stderr_contains(hit).run();
    }
}

#[cargo_test]
fn workspace_resolve_cache_reuses_unchanged_workspace() {
    let project = workspace_resolve_cache_project();

    workspace_resolve_cache_command(&project, "check --package selected")
        .with_stderr_does_not_contain(WORKSPACE_RESOLVE_CACHE_HIT)
        .run();

    workspace_resolve_cache_command(&project, "check --package selected")
        .with_stderr_contains(WORKSPACE_RESOLVE_CACHE_HIT)
        .run();
}

#[cargo_test]
fn workspace_resolve_cache_matches_qualified_member_specs() {
    let project = workspace_resolve_cache_project();
    project.change_file("external/Cargo.toml", &basic_manifest("other", "0.2.0"));
    project.change_file(
        "selected/Cargo.toml",
        &format!(
            "{}\n[dependencies]\nexternal = {{ package = 'other', path = '../external' }}",
            basic_manifest("selected", "0.1.0")
        ),
    );

    workspace_resolve_cache_command(&project, "check -p selected").run();
    workspace_resolve_cache_command(&project, "check -p other@0.1.0")
        .with_stderr_contains(WORKSPACE_RESOLVE_CACHE_HIT)
        .run();
    workspace_resolve_cache_command(&project, "check -p other@0.2.0")
        .with_stderr_does_not_contain(WORKSPACE_RESOLVE_CACHE_HIT)
        .run();
}

#[cargo_test]
fn workspace_resolve_cache_miss_preserves_config_patch_warnings() {
    let project = project()
        .file(
            "Cargo.toml",
            r#"
                [package]
                name = "demo"
                version = "0.1.0"
                edition = "2024"

                [dependencies]
                mydep = "1"
            "#,
        )
        .file("src/lib.rs", "")
        .file("dep/Cargo.toml", &basic_manifest("mydep", "1.0.0"))
        .file("dep/src/lib.rs", "")
        .file(
            ".cargo/config.toml",
            r#"
                [patch.crates-io]
                mydep = { path = "dep", version = "1.0.0+ignore" }
            "#,
        )
        .build();
    project.cargo("generate-lockfile --offline").run();
    let output = workspace_resolve_cache_command(&project, "tree --locked --offline -p demo")
        .exec_with_output()
        .unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    // Both lockfile reads and patch registration diagnose the version.
    assert_eq!(
        stderr.matches("includes semver metadata").count(),
        3,
        "{stderr}"
    );
}

#[cfg(unix)]
#[cargo_test]
fn workspace_resolve_cache_miss_preserves_config_env_warnings() {
    let project = workspace_resolve_cache_project();
    project.cargo("generate-lockfile --offline").run();
    let output = workspace_resolve_cache_command(&project, "tree --locked --offline -p selected")
        .env("CARGO_patch", "unused")
        .exec_with_output()
        .unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert_eq!(stderr.matches("CARGO_patch").count(), 3, "{stderr}");
}

#[cargo_test]
fn workspace_resolve_cache_miss_still_checks_locked_dependencies() {
    let project = workspace_resolve_cache_project();
    project.change_file(
        "Cargo.toml",
        r#"[workspace]
            resolver = "2"
            members = ["selected", "other", "external"]
        "#,
    );
    let check = || workspace_resolve_cache_command(&project, "check --locked -p selected");
    workspace_resolve_cache_command(&project, "check -p selected").run();
    let lockfile = project.read_lockfile();
    let before = project.read_file("external/Cargo.toml");
    project.change_file("external/Cargo.toml", &basic_manifest("external", "0.2.0"));
    check()
        .with_status(101)
        .with_stderr_contains("[..]--locked[..]")
        .with_stderr_does_not_contain(WORKSPACE_RESOLVE_CACHE_HIT)
        .run();
    assert_eq!(lockfile, project.read_lockfile());
    project.change_file("external/Cargo.toml", &before);
    check()
        .with_stderr_contains(WORKSPACE_RESOLVE_CACHE_HIT)
        .run();
}

#[cfg(unix)]
#[cargo_test]
fn workspace_resolve_cache_survives_switching_workspace_wrappers() {
    let project = workspace_resolve_cache_project();
    let check = || workspace_resolve_cache_command(&project, "check -p selected");
    check().run();
    check().env("RUSTC_WORKSPACE_WRAPPER", "env").run();

    let full_resolve =
        "[..]resolve_with_registry:resolve_with_previous:register_patch_entries:[..]";
    check()
        .with_stderr_contains(WORKSPACE_RESOLVE_CACHE_HIT)
        .with_stderr_does_not_contain(full_resolve)
        .run();
    check()
        .env("RUSTC_WORKSPACE_WRAPPER", "env")
        .with_stderr_contains(WORKSPACE_RESOLVE_CACHE_HIT)
        .with_stderr_does_not_contain(full_resolve)
        .run();
}

#[cargo_test]
fn workspace_resolve_cache_reuses_both_branches() {
    Package::new("external", "0.1.0").publish();
    let project = workspace_resolve_cache_project();
    let root = project.read_file("Cargo.toml");
    project.change_file(
        "Cargo.toml",
        &format!("{root}\n[patch.crates-io]\nexternal = {{ path = \"external\" }}\n"),
    );
    project.change_file("selected/Cargo.toml", &basic_manifest("selected", "0.1.0"));
    let manifest = "other/Cargo.toml";
    let first = project.read_file(manifest);
    let second = format!("{first}\n[dependencies]\nexternal = '0.1'\n");
    let unused_patch = "[..]was not used in the crate graph[..]";
    let check = || workspace_resolve_cache_command(&project, "check -p selected");
    check().with_stderr_contains(unused_patch).run();
    let first_lock = project.read_lockfile();
    project.change_file(manifest, &second);
    check()
        .with_stderr_does_not_contain(WORKSPACE_RESOLVE_CACHE_HIT)
        .with_stderr_does_not_contain(unused_patch)
        .run();
    let second_lock = project.read_lockfile();
    assert_ne!(first_lock, second_lock);

    project.change_file(manifest, &first);
    project.change_file("Cargo.lock", &first_lock);
    check()
        .with_stderr_contains(WORKSPACE_RESOLVE_CACHE_HIT)
        .with_stderr_contains(unused_patch)
        .run();
    project.change_file(manifest, &second);
    project.change_file("Cargo.lock", &second_lock);
    check()
        .with_stderr_contains(WORKSPACE_RESOLVE_CACHE_HIT)
        .with_stderr_does_not_contain(unused_patch)
        .run();
}

#[cfg(unix)]
#[cargo_test]
fn workspace_resolve_cache_recovers_after_symlinking_lockfile() {
    let project = workspace_resolve_cache_project();
    let check = || workspace_resolve_cache_command(&project, "check -p selected");
    check().run();
    check().env("RUSTFLAGS", "--cfg=second").run();

    let lockfile = project.root().join("Cargo.lock");
    let target = project.root().join("shared.lock");
    fs::rename(&lockfile, &target).unwrap();
    std::os::unix::fs::symlink(target, &lockfile).unwrap();
    check().run();
    assert!(lockfile.is_symlink());
    check()
        .with_stderr_contains(WORKSPACE_RESOLVE_CACHE_HIT)
        .run();
}

#[cargo_test]
fn workspace_resolve_cache_applies_edited_profiles() {
    let manifest = format!(
        "{}\n[profile.dev]\ndebug-assertions = true\n",
        basic_manifest("selected", "0.1.0")
    );
    let project = project()
        .file("Cargo.toml", &manifest)
        .file(
            "src/main.rs",
            "fn main() { println!(\"{}\", cfg!(debug_assertions)); }",
        )
        .build();

    workspace_resolve_cache_command(&project, "run --package selected")
        .with_stdout_data(str![[r#"
true

"#]])
        .run();
    project.change_file("Cargo.toml", &manifest.replace("= true", "= false"));
    workspace_resolve_cache_command(&project, "run --package selected")
        .with_stderr_contains(WORKSPACE_RESOLVE_CACHE_HIT)
        .with_stdout_data(str![[r#"
false

"#]])
        .run();
}

#[cargo_test]
fn workspace_resolve_cache_applies_edited_workspace_lints() {
    // A later cache hit can follow a full workspace resolution in the same command.
    const FULL_RESOLVE: &str =
        "[..]resolve_with_registry:resolve_with_previous:register_patch_entries:[..]";
    let manifest = format!(
        "{}\n[lints]\nworkspace = true\n[workspace.lints.rust]\nunused_variables = 'allow'\n",
        basic_manifest("selected", "0.1.0")
    );
    let project = project()
        .file("Cargo.toml", &manifest)
        .file("src/main.rs", "fn main() { let value = 17; }")
        .build();

    workspace_resolve_cache_command(&project, "check --package selected").run();
    project.change_file("Cargo.toml", &manifest.replace("'allow'", "'deny'"));
    workspace_resolve_cache_command(&project, "check --package selected")
        .with_status(101)
        .with_stderr_contains(WORKSPACE_RESOLVE_CACHE_HIT)
        .with_stderr_does_not_contain(FULL_RESOLVE)
        .with_stderr_contains("[ERROR] unused variable: `value`")
        .run();
    project.change_file("Cargo.toml", &manifest);
    workspace_resolve_cache_command(&project, "check --package selected")
        .with_stderr_contains(WORKSPACE_RESOLVE_CACHE_HIT)
        .with_stderr_does_not_contain(FULL_RESOLVE)
        .run();
}

#[cargo_test]
fn workspace_resolve_cache_does_not_publish_a_noncanonical_locked_file() {
    let project = workspace_resolve_cache_project();
    workspace_resolve_cache_command(&project, "build -p selected").run();
    let cache = project.build_dir().join(".cargo-resolve-cache-v1");
    let fingerprint = fs::read(&cache).unwrap();

    let original = project.read_lockfile();
    let equivalent = original.replacen("[[package]]", "\n[[package]]", 1);
    assert_ne!(equivalent, original);
    project.change_file("Cargo.lock", &equivalent);
    workspace_resolve_cache_command(&project, "build --locked -p selected").run();

    assert_eq!(project.read_lockfile(), equivalent);
    assert_eq!(fs::read(cache).unwrap(), fingerprint);
}

#[cfg(unix)]
#[cargo_test]
fn workspace_resolve_cache_replaces_a_symlink() {
    let project = workspace_resolve_cache_project();
    let target = project.root().join("sentinel");
    let cache = project.build_dir().join(".cargo-resolve-cache-v1");
    workspace_resolve_cache_command(&project, "check --package selected").run();
    let valid_marker = fs::read(&cache).unwrap();
    fs::rename(&cache, &target).unwrap();
    std::os::unix::fs::symlink(&target, &cache).unwrap();

    workspace_resolve_cache_command(&project, "check --package selected")
        .with_stderr_does_not_contain(WORKSPACE_RESOLVE_CACHE_HIT)
        .run();
    assert_eq!(fs::read(target).unwrap(), valid_marker);
    assert!(!cache.is_symlink());
    workspace_resolve_cache_command(&project, "check --package selected")
        .with_stderr_contains(WORKSPACE_RESOLVE_CACHE_HIT)
        .run();
}

#[cargo_test]
fn workspace_resolve_cache_ignores_execution_only_environment() {
    let project = workspace_resolve_cache_project();

    workspace_resolve_cache_command(&project, "check --package selected")
        .env("RUST_MIN_STACK", "8388608")
        .env("CARGO_BUILD_JOBS", "1")
        .env("CARGO_TERM_PROGRESS_WHEN", "never")
        .with_stderr_does_not_contain(WORKSPACE_RESOLVE_CACHE_HIT)
        .run();

    workspace_resolve_cache_command(&project, "check --package selected")
        .env("RUST_MIN_STACK", "16777216")
        .env("CARGO_BUILD_JOBS", "2")
        .env("CARGO_TERM_PROGRESS_WHEN", "auto")
        .with_stderr_contains(WORKSPACE_RESOLVE_CACHE_HIT)
        .run();

    workspace_resolve_cache_command(&project, "check --package selected")
        .env("RUSTFLAGS", "--cfg=workspace_resolve_cache_semantic_change")
        .with_stderr_does_not_contain(WORKSPACE_RESOLVE_CACHE_HIT)
        .run();
}

#[cargo_test]
fn workspace_resolve_cache_reuses_metadata_resolution_for_check() {
    let project = workspace_resolve_cache_project();

    workspace_resolve_cache_command(&project, "metadata --format-version 1")
        .with_stderr_does_not_contain(WORKSPACE_RESOLVE_CACHE_HIT)
        .run();

    workspace_resolve_cache_command(&project, "check --package selected")
        .with_stderr_contains(WORKSPACE_RESOLVE_CACHE_HIT)
        .run();
}

#[cargo_test]
#[cfg(unix)]
fn workspace_resolve_cache_rejects_replaced_lockfile_after_loading() {
    Package::new("registry-dependency", "1.0.0").publish();
    Package::new("registry-dependency", "1.0.1").publish();

    let project = workspace_resolve_cache_project();
    project.change_file(
        "selected/Cargo.toml",
        r#"
            [package]
            name = "selected"
            version = "0.1.0"
            edition = "2021"

            [dependencies]
            registry-dependency = "1"
        "#,
    );

    project
        .cargo("update registry-dependency --precise 1.0.0")
        .run();
    workspace_resolve_cache_command(&project, "metadata --format-version 1 --locked").run();
    let old_lockfile = project.read_lockfile();

    project
        .cargo("update registry-dependency --precise 1.0.1")
        .run();
    workspace_resolve_cache_command(&project, "metadata --format-version 1 --locked").run();

    let current_lockfile = project.read_lockfile();
    assert_ne!(old_lockfile, current_lockfile);

    // Pause Cargo on the old file descriptor while the pathname and the cache
    // marker describe the new resolution. The marker itself stays a regular file.
    let lock_path = project.root().join("Cargo.lock");
    fs::remove_file(&lock_path).unwrap();
    assert!(
        Command::new("mkfifo")
            .arg(&lock_path)
            .status()
            .expect("a FIFO can be created")
            .success()
    );

    let mut child =
        workspace_resolve_cache_command(&project, "metadata --format-version 1 --locked")
            .build_command()
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();

    let (opened_sender, opened_receiver) = mpsc::channel();
    let (continue_sender, continue_receiver) = mpsc::channel();
    let writer = thread::spawn(move || {
        let mut old_file = fs::OpenOptions::new().write(true).open(lock_path).unwrap();
        opened_sender.send(()).unwrap();
        continue_receiver
            .recv_timeout(slow_cpu_multiplier(15))
            .expect("lockfile replacement should not deadlock");
        old_file.write_all(old_lockfile.as_bytes()).unwrap();
    });

    if opened_receiver
        .recv_timeout(slow_cpu_multiplier(15))
        .is_err()
    {
        let _ = child.kill();
        panic!("Cargo did not open the old lockfile");
    }

    // Replace the path rather than mutating the file descriptor Cargo already
    // locked, mirroring an editor or Git atomically installing a new lockfile.
    let replacement = project.root().join("Cargo.lock.concurrent");
    fs::write(&replacement, current_lockfile).unwrap();
    fs::rename(&replacement, project.root().join("Cargo.lock")).unwrap();
    continue_sender.send(()).unwrap();
    writer.join().unwrap();

    let attempts = u32::try_from(slow_cpu_multiplier(15).as_millis() / 100).unwrap();
    let completion = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        retry(attempts, || child.try_wait().unwrap())
    }));
    if let Err(panic) = completion {
        let _ = child.kill();
        let _ = child.wait();
        std::panic::resume_unwind(panic);
    }

    let output = child.wait_with_output().unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    assert!(
        !stderr.contains("reusing the cached workspace resolution"),
        "an old in-memory graph was paired with the replacement lockfile: {stderr}"
    );

    let metadata: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let versions: Vec<_> = metadata["packages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|package| package["name"] == "registry-dependency")
        .map(|package| package["version"].as_str().unwrap())
        .collect();
    assert_eq!(versions, ["1.0.1"]);
}

#[cargo_test]
fn workspace_resolve_cache_respects_explicit_opt_out() {
    let project = workspace_resolve_cache_project();

    for _ in 0..2 {
        project
            .cargo("check --package selected")
            .env("CARGO_EXPERIMENTAL_RESOLVE_CACHE", "0")
            .env("CARGO_LOG", "cargo::ops::resolve=debug")
            .with_stderr_does_not_contain(WORKSPACE_RESOLVE_CACHE_HIT)
            .run();
    }

    assert!(!project.build_dir().join(".cargo-resolve-cache-v1").exists());
}

#[cargo_test]
fn workspace_resolve_cache_preserves_dependency_feature_kinds() {
    let project = project()
        .file(
            "Cargo.toml",
            r#"
                [workspace]
                resolver = "2"
                members = ["selected"]
                exclude = ["external"]
            "#,
        )
        .file(
            "selected/Cargo.toml",
            r#"
                [package]
                name = "selected"
                version = "0.1.0"
                edition = "2021"

                [dependencies]
                external = { path = "../external", features = ["normal"] }

                [build-dependencies]
                external = { path = "../external", features = ["build"] }

                [dev-dependencies]
                external = { path = "../external", features = ["dev"] }
            "#,
        )
        .file("selected/build.rs", "fn main() { external::build(); }")
        .file(
            "selected/src/lib.rs",
            r#"
                pub fn normal() {
                    external::normal();
                }

                #[cfg(test)]
                mod tests {
                    #[test]
                    fn dev_dependency_features() {
                        external::dev();
                    }
                }
            "#,
        )
        .file(
            "external/Cargo.toml",
            r#"
                [package]
                name = "external"
                version = "0.1.0"
                edition = "2021"

                [features]
                normal = []
                build = []
                dev = []
            "#,
        )
        .file(
            "external/src/lib.rs",
            r#"
                #[cfg(feature = "normal")]
                pub fn normal() {}

                #[cfg(feature = "build")]
                pub fn build() {}

                #[cfg(feature = "dev")]
                pub fn dev() {}
            "#,
        )
        .build();

    workspace_resolve_cache_command(&project, "check --package selected --all-targets")
        .with_stderr_does_not_contain(WORKSPACE_RESOLVE_CACHE_HIT)
        .run();
    workspace_resolve_cache_command(&project, "check --package selected --all-targets")
        .with_stderr_contains(WORKSPACE_RESOLVE_CACHE_HIT)
        .run();
}

#[cargo_test]
fn workspace_resolve_cache_invalidates_unselected_workspace_member() {
    let project = workspace_resolve_cache_project();

    workspace_resolve_cache_command(&project, "check --package selected").run();
    workspace_resolve_cache_command(&project, "check --package selected")
        .with_stderr_contains(WORKSPACE_RESOLVE_CACHE_HIT)
        .run();

    project.change_file(
        "other/Cargo.toml",
        r#"
            [package]
            name = "other"
            version = "0.1.0"
            edition = "2021"

            [dependencies]
            external = { path = "../external" }
        "#,
    );

    workspace_resolve_cache_command(&project, "check --locked --package selected")
        .with_status(101)
        .with_stderr_contains(
            "[..]cannot update the lock file [..] because --locked was passed[..]",
        )
        .with_stderr_does_not_contain(WORKSPACE_RESOLVE_CACHE_HIT)
        .run();
}

#[cargo_test]
fn workspace_resolve_cache_checks_vendored_optional_dependencies() {
    Package::new("optional", "1.0.0").publish();
    let project = project()
        .file(
            "Cargo.toml",
            &format!(
                "{}\n[dependencies]\noptional = {{ version = '1', optional = true }}",
                basic_manifest("app", "0.1.0")
            ),
        )
        .file("src/lib.rs", "")
        .build();
    project.cargo("vendor --respect-source-config").run();
    project.change_file(
        ".cargo/config.toml",
        "[source.crates-io]\nreplace-with = 'vendor'\n[source.vendor]\ndirectory = 'vendor'",
    );

    let check = || workspace_resolve_cache_command(&project, "check --locked");
    check().run();
    fs::remove_dir_all(project.root().join("vendor/optional")).unwrap();
    check()
        .with_status(101)
        .with_stderr_contains("[..]no matching package named `optional` found[..]")
        .run();
}

#[cargo_test]
fn workspace_resolve_cache_invalidates_external_path_dependency() {
    let project = workspace_resolve_cache_project();

    workspace_resolve_cache_command(&project, "check --package selected").run();
    workspace_resolve_cache_command(&project, "check --package selected")
        .with_stderr_contains(WORKSPACE_RESOLVE_CACHE_HIT)
        .run();

    project.change_file("external/Cargo.toml", &basic_manifest("external", "0.1.1"));

    workspace_resolve_cache_command(&project, "check --locked --package selected")
        .with_status(101)
        .with_stderr_contains(
            "[..]cannot update the lock file [..] because --locked was passed[..]",
        )
        .with_stderr_does_not_contain(WORKSPACE_RESOLVE_CACHE_HIT)
        .run();
}

#[cargo_test]
fn workspace_resolve_cache_invalidates_inherited_path_dependency_version() {
    let project = project()
        .file(
            "Cargo.toml",
            r#"
                [package]
                name = "app"
                version = "0.1.0"
                edition = "2024"

                [dependencies]
                dep = { path = "external/dep" }
            "#,
        )
        .file("src/lib.rs", "pub use dep::*;")
        .file(
            "external/Cargo.toml",
            "[workspace]\nmembers = ['dep']\npackage.version = '0.1.0'",
        )
        .file(
            "external/dep/Cargo.toml",
            "[package]\nname = 'dep'\nversion.workspace = true\nedition = '2024'",
        )
        .file("external/dep/src/lib.rs", "")
        .build();

    workspace_resolve_cache_command(&project, "check").run();
    workspace_resolve_cache_command(&project, "check --locked")
        .with_stderr_contains(WORKSPACE_RESOLVE_CACHE_HIT)
        .run();

    project.change_file(
        "external/Cargo.toml",
        "[workspace]\nmembers = ['dep']\npackage.version = '0.2.0'",
    );

    workspace_resolve_cache_command(&project, "check --locked")
        .with_status(101)
        .with_stderr_contains(
            "[..]cannot update the lock file [..] because --locked was passed[..]",
        )
        .run();
}

#[cargo_test]
fn workspace_resolve_cache_invalidates_unused_path_patch() {
    Package::new("dep", "1.0.0").publish();
    let project = project()
        .file(
            "Cargo.toml",
            r#"
                [package]
                name = "app"
                version = "0.1.0"
                edition = "2024"

                [dependencies]
                dep = "1"

                [patch.crates-io]
                dep = { path = "dep" }
            "#,
        )
        .file("src/lib.rs", "pub use dep;")
        .file("dep/Cargo.toml", &basic_manifest("dep", "0.1.0"))
        .file("dep/src/lib.rs", "")
        .build();

    workspace_resolve_cache_command(&project, "check").run();
    workspace_resolve_cache_command(&project, "check --locked")
        .with_stderr_contains(WORKSPACE_RESOLVE_CACHE_HIT)
        .run();

    project.change_file("dep/Cargo.toml", &basic_manifest("dep", "1.0.0"));
    workspace_resolve_cache_command(&project, "check --locked")
        .with_status(101)
        .with_stderr_contains(
            "[..]cannot update the lock file [..] because --locked was passed[..]",
        )
        .run();
}

#[cargo_test]
fn workspace_resolve_cache_invalidates_configuration() {
    let project = workspace_resolve_cache_project();

    workspace_resolve_cache_command(&project, "check --package selected").run();
    workspace_resolve_cache_command(&project, "check --package selected")
        .with_stderr_contains(WORKSPACE_RESOLVE_CACHE_HIT)
        .run();

    project.change_file(".cargo/config.toml", "[net]\nretry = 3\n");

    workspace_resolve_cache_command(&project, "check --package selected")
        .with_stderr_does_not_contain(WORKSPACE_RESOLVE_CACHE_HIT)
        .run();
    workspace_resolve_cache_command(&project, "check --package selected")
        .with_stderr_contains(WORKSPACE_RESOLVE_CACHE_HIT)
        .run();
}

#[cargo_test]
fn workspace_resolve_cache_reuses_local_required_target_features() {
    let project = workspace_resolve_cache_project();
    project.change_file(
        "selected/Cargo.toml",
        r#"
            [package]
            name = "selected"
            version = "0.1.0"
            edition = "2021"

            [dependencies]
            external = { path = "../external" }

            [features]
            gated = []

            [[bin]]
            name = "gated"
            path = "src/gated.rs"
            required-features = ["gated"]
        "#,
    );
    project.change_file("selected/src/gated.rs", "fn main() {}\n");

    workspace_resolve_cache_command(&project, "metadata --format-version 1")
        .with_stderr_does_not_contain(WORKSPACE_RESOLVE_CACHE_HIT)
        .run();
    workspace_resolve_cache_command(&project, "check --package selected --lib")
        .with_stderr_contains(WORKSPACE_RESOLVE_CACHE_HIT)
        .run();

    workspace_resolve_cache_command(
        &project,
        "check --package selected --bin gated --features gated",
    )
    .with_stderr_contains(WORKSPACE_RESOLVE_CACHE_HIT)
    .run();

    assert!(project.build_dir().join(".cargo-resolve-cache-v1").exists());
}

#[cargo_test]
fn workspace_resolve_cache_ignores_dependency_required_target_features() {
    let project = workspace_resolve_cache_project();
    project.change_file(
        "selected/Cargo.toml",
        r#"
            [package]
            name = "selected"
            version = "0.1.0"
            edition = "2021"

            [dependencies]
            external = { path = "../external" }

            [[bin]]
            name = "gated"
            path = "src/gated.rs"
            required-features = ["external/gated"]
        "#,
    );
    project.change_file(
        "external/Cargo.toml",
        r#"
            [package]
            name = "external"
            version = "0.1.0"
            edition = "2021"

            [features]
            gated = []
        "#,
    );
    project.change_file("selected/src/gated.rs", "fn main() {}\n");

    for _ in 0..2 {
        workspace_resolve_cache_command(
            &project,
            "check --package selected --bin gated --features external/gated",
        )
        .with_stderr_does_not_contain(WORKSPACE_RESOLVE_CACHE_HIT)
        .run();
    }

    assert!(!project.build_dir().join(".cargo-resolve-cache-v1").exists());
}

#[cargo_test]
fn workspace_resolve_cache_allows_unselected_required_target_features() {
    let project = workspace_resolve_cache_project();
    project.change_file(
        "other/Cargo.toml",
        r#"
            [package]
            name = "other"
            version = "0.1.0"
            edition = "2021"

            [features]
            gated = []

            [[bin]]
            name = "gated"
            path = "src/gated.rs"
            required-features = ["gated"]
        "#,
    );
    project.change_file("other/src/gated.rs", "fn main() {}\n");

    workspace_resolve_cache_command(&project, "check --package selected")
        .with_stderr_does_not_contain(WORKSPACE_RESOLVE_CACHE_HIT)
        .run();
    workspace_resolve_cache_command(&project, "check --package selected")
        .with_stderr_contains(WORKSPACE_RESOLVE_CACHE_HIT)
        .run();
}

#[cargo_test]
fn repeated_path_dependencies_preserve_member_discovery_order() {
    let p = project()
        .file("Cargo.toml", r#"[workspace]
            members = ["first", "last"]
            exclude = ["other"]"#)
        .file("first/Cargo.toml", &format!(
            "{}\n[dependencies]\nshared = {{ path = '../shared lib' }}\nother = {{ path = '../other' }}",
            basic_manifest("first", "0.1.0")
        ))
        .file("first/src/lib.rs", "")
        .file("last/Cargo.toml", &format!(
            "{}\n[dependencies]\nrenamed = {{ package = 'shared', path = '../shared lib' }}\nother = {{ path = '../other' }}",
            basic_manifest("last", "0.1.0")
        ))
        .file("last/src/lib.rs", "")
        .file("shared lib/Cargo.toml", &basic_manifest("shared", "0.1.0"))
        .file("shared lib/src/lib.rs", "")
        .file("other/Cargo.toml", &basic_manifest("other", "0.1.0"))
        .file("other/src/lib.rs", "")
        .build();
    let output = p.cargo("metadata --format-version=1 --no-deps").run();
    let metadata: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let names: Vec<_> = metadata["packages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["first", "shared", "last"]);
}
