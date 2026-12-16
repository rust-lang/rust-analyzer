use test_utils::skip_slow_tests;

use crate::support::Project;

fn message_contains(message: &lsp_types::Message, p: &str) -> bool {
    match message {
        lsp_types::Message::String(s) => s.contains(p),
        lsp_types::Message::MarkupContent(mc) => mc.value.contains(p),
    }
}

#[test]
fn test_flycheck_diagnostics_for_unused_variable() {
    if skip_slow_tests() {
        return;
    }

    let server = Project::with_fixture(
        r#"
//- /Cargo.toml
[package]
name = "foo"
version = "0.0.0"

//- /src/main.rs
fn main() {
    let x = 1;
}
"#,
    )
    .with_config(serde_json::json!({
        "checkOnSave": true,
    }))
    .server()
    .wait_until_workspace_is_loaded();

    let diagnostics = server.wait_for_diagnostics();
    assert!(
        diagnostics.diagnostics.iter().any(|d| message_contains(&d.message, "unused variable")),
        "expected unused variable diagnostic, got: {:?}",
        diagnostics.diagnostics,
    );
}

#[test]
fn test_flycheck_output_uses_build_directory() {
    if skip_slow_tests() {
        return;
    }

    let server = Project::with_fixture(
        r#"
//- /.cargo/config.toml
[build]
build-dir = "build"

//- /Cargo.toml
[package]
name = "foo"
version = "0.0.0"

//- /src/main.rs
fn main() {
    let x = 1;
}
"#,
    )
    .with_config(serde_json::json!({
        "checkOnSave": true,
    }))
    .server()
    .wait_until_workspace_is_loaded();

    _ = server.wait_for_diagnostics();
    assert!(server.path().join("build/flycheck0/stdout").exists());
    assert!(server.path().join("build/flycheck0/stderr").exists());
}

#[test]
fn test_flycheck_diagnostic_cleared_after_fix() {
    if skip_slow_tests() {
        return;
    }

    let server = Project::with_fixture(
        r#"
//- /Cargo.toml
[package]
name = "foo"
version = "0.0.0"

//- /src/main.rs
fn main() {
    let x = 1;
}
"#,
    )
    .with_config(serde_json::json!({
        "checkOnSave": true,
    }))
    .server()
    .wait_until_workspace_is_loaded();

    // Wait for the unused variable diagnostic to appear.
    let diagnostics = server.wait_for_diagnostics();
    assert!(
        diagnostics.diagnostics.iter().any(|d| message_contains(&d.message, "unused variable")),
        "expected unused variable diagnostic, got: {:?}",
        diagnostics.diagnostics,
    );

    // Fix the code by removing the unused variable.
    server.write_file_and_save("src/main.rs", "fn main() {}\n".to_owned());

    // Wait for diagnostics to be cleared.
    server.wait_for_diagnostics_cleared();
}

#[test]
fn test_flycheck_diagnostic_with_override_command() {
    if skip_slow_tests() {
        return;
    }

    let server = Project::with_fixture(
        r#"
//- /Cargo.toml
[package]
name = "foo"
version = "0.0.0"

//- /src/main.rs
fn main() {}
"#,
    )
    .with_config(serde_json::json!({
        "checkOnSave": true,
        "check": {
            "overrideCommand": ["rustc", "--error-format=json", "$saved_file"]
        }
    }))
    .server()
    .wait_until_workspace_is_loaded();

    server.write_file_and_save("src/main.rs", "fn main() {\n    let x = 1;\n}\n".to_owned());

    let diagnostics = server.wait_for_diagnostics();
    assert!(
        diagnostics.diagnostics.iter().any(|d| message_contains(&d.message, "unused variable")),
        "expected unused variable diagnostic, got: {:?}",
        diagnostics.diagnostics,
    );
}

#[test]
fn test_flycheck_workspace_override_command() {
    if skip_slow_tests() {
        return;
    }

    let server = Project::with_fixture(
        r#"
//- /$$CONFIG_DIR$$/rust-analyzer.toml
check.overrideCommand = ["rustc", "--error-format=json", "{saved_file}"]

//- /Cargo.toml
[workspace]
members = ["member"]

//- /rust-analyzer.toml
check.overrideCommand = ["rustc", "--error-format=json", "--cfg", "local_check", "{saved_file}"]

//- /member/Cargo.toml
[package]
name = "member"
version = "0.0.0"

//- /member/src/main.rs
fn main() {}
"#,
    )
    .with_config(serde_json::json!({ "checkOnSave": true }))
    .server_with_lock(true)
    .wait_until_workspace_is_loaded();

    server.write_file_and_save(
        "member/src/main.rs",
        r#"
#[cfg(local_check)]
compile_error!("workspace command");
#[cfg(not(local_check))]
compile_error!("user command");
fn main() {}
"#
        .to_owned(),
    );
    let diagnostics = server.wait_for_diagnostics();
    assert!(
        diagnostics.diagnostics.iter().any(|d| message_contains(&d.message, "workspace command")),
        "expected the workspace override, got: {:?}",
        diagnostics.diagnostics,
    );
}

#[test]
fn test_flycheck_dependent_workspace_with_package_checks() {
    check_dependent_workspace(true);
}

#[test]
fn test_flycheck_dependent_workspace_with_save_disabled() {
    check_dependent_workspace(false);
}

fn check_dependent_workspace(check_on_save: bool) {
    if skip_slow_tests() {
        return;
    }

    let server = Project::with_fixture(
        r#"
//- /a/Cargo.toml
[package]
name = "a"
version = "0.0.0"

//- /a/rust-analyzer.toml
check.workspace = false

//- /a/src/lib.rs
pub fn f() {}

//- /b/Cargo.toml
[package]
name = "b"
version = "0.0.0"

[dependencies]
a = { path = "../a" }

//- /b/rust-analyzer.toml
checkOnSave = true
check.ignore = []
check.overrideCommand = [
    "rustc", "--error-format=json", "--crate-type=lib", "--emit=metadata",
    "--cfg", "from_b", "{saved_file}",
]

//- /b/src/lib.rs
pub fn g() { a::f(); }
"#,
    )
    .root("a")
    .root("b")
    .with_config(serde_json::json!({
        "checkOnSave": check_on_save,
        "check": {
            "ignore": ["unused_variables"],
            "overrideCommand": [
                "rustc", "--error-format=json", "--crate-type=lib", "--emit=metadata", "{saved_file}"
            ]
        }
    }))
    .server()
    .wait_until_workspace_is_loaded();

    // Only B enables this code and reports the lint on a file in A.
    server
        .write_file_and_save("a/src/lib.rs", "pub fn f() { #[cfg(from_b)] let x = 1; }".to_owned());
    let diagnostics = server.wait_for_diagnostics();
    assert!(
        diagnostics.diagnostics.iter().any(|d| message_contains(&d.message, "unused variable")),
        "expected the dependent workspace's diagnostic, got: {:?}",
        diagnostics.diagnostics,
    );
}

#[test]
fn test_flycheck_external_workspace_member() {
    if skip_slow_tests() {
        return;
    }

    let server = Project::with_fixture(
        r#"
//- /workspace/Cargo.toml
[workspace]
members = ["../sibling"]

//- /workspace/rust-analyzer.toml
check.workspace = false
check.overrideCommand = ["rustc", "--error-format=json", "--crate-type=lib", "{saved_file}"]

//- /sibling/Cargo.toml
[package]
name = "sibling"
version = "0.0.0"
workspace = "../workspace"

//- /sibling/src/lib.rs
pub fn f() {}
"#,
    )
    .root("workspace")
    .with_config(serde_json::json!({ "checkOnSave": true }))
    .server()
    .wait_until_workspace_is_loaded();

    server.write_file_and_save(
        "sibling/src/lib.rs",
        r#"compile_error!("package check");"#.to_owned(),
    );
    let diagnostics = server.wait_for_diagnostics();
    assert!(
        diagnostics.diagnostics.iter().any(|d| message_contains(&d.message, "package check")),
        "expected a package check for the external member, got: {:?}",
        diagnostics.diagnostics,
    );
}

#[test]
fn test_flycheck_diagnostics_with_override_command_cleared_after_fix() {
    if skip_slow_tests() {
        return;
    }

    // Start with a program that is lint clean.
    let server = Project::with_fixture(
        r#"
//- /Cargo.toml
[package]
name = "foo"
version = "0.0.0"

//- /src/main.rs
fn main() {}
"#,
    )
    .with_config(serde_json::json!({
        "checkOnSave": true,
        "check": {
        "overrideCommand": ["rustc", "--error-format=json", "$saved_file"]
        }
    }))
    .server()
    .wait_until_workspace_is_loaded();

    // Introduce an unused variable.
    server.write_file_and_save("src/main.rs", "fn main() {\n    let x = 1;\n}\n".to_owned());

    let diags = server.wait_for_diagnostics();
    assert!(
        diags.diagnostics.iter().any(|d| message_contains(&d.message, "unused variable")),
        "expected unused variable diagnostic, got: {:?}",
        diags.diagnostics,
    );

    // Fix it and verify that diagnostics are cleared.
    server.write_file_and_save("src/main.rs", "fn main() {\n    let _x = 1;\n}\n".to_owned());
    server.wait_for_diagnostics_cleared();
}
