// `asbuilt conform` as a user runs it, over the conform fixture: three
// crates (web, service, domain) in layers, and service's two modules in
// layers of their own. The fixture conforms as committed; a test that
// needs a violation copies it and adds one wrong-way reference.

mod common;

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use asbuilt::commands::{self, CliError, Format};
use asbuilt::conform::PASTE_HEADER;
use common::Workspace;
use serde_json::{Value, json};

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/conform")
}

fn scratch_copy() -> Workspace {
    let ws = Workspace::new();
    ws.copy_from(&fixture());
    ws
}

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_asbuilt"))
        .args(args)
        .output()
        .unwrap()
}

fn conform(root: &Path, args: &[&str]) -> Output {
    let mut all = vec!["conform", root.to_str().unwrap()];
    all.extend_from_slice(args);
    run(&all)
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).replace("\r\n", "\n")
}

fn json_of(out: &Output) -> Value {
    serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}{}", text(&out.stdout), text(&out.stderr)))
}

/// The report of the architecture named `name`.
fn architecture<'a>(report: &'a Value, name: &str) -> &'a Value {
    report["architectures"]
        .as_array()
        .and_then(|all| all.iter().find(|a| a["name"] == name))
        .unwrap_or_else(|| panic!("no architecture {name} in {report:#}"))
}

/// The service calls up into the web crate: the crate architecture's
/// violation, and outside the service architecture's scope.
fn service_calls_web(ws: &Workspace) {
    ws.append("service/Cargo.toml", "web = { path = \"../web\" }\n");
    ws.append(
        "service/src/logic.rs",
        "\npub fn render() -> domain::Order {\n    web::serve()\n}\n",
    );
}

/// The service's logic calls up into its api: the service
/// architecture's violation.
fn logic_calls_api(ws: &Workspace) {
    ws.append(
        "service/src/logic.rs",
        "\npub fn again() -> domain::Order {\n    crate::api::handle()\n}\n",
    );
}

#[test]
fn conform_passes_a_model_that_keeps_its_rules() {
    let out = conform(&fixture(), &["--format", "json"]);
    assert_eq!(
        (out.status.code(), &json_of(&out)["conforms"]),
        (Some(0), &json!(true)),
        "{}",
        text(&out.stderr)
    );
}

#[test]
fn a_conforming_root_says_so_on_stdout_and_nothing_on_stderr() {
    let out = conform(&fixture(), &[]);
    assert_eq!(
        (text(&out.stdout), text(&out.stderr)),
        (
            "conform conforms to crates, service\n".to_string(),
            String::new()
        )
    );
}

#[test]
fn conform_names_each_relation_that_breaks_a_rule() {
    let ws = scratch_copy();
    service_calls_web(&ws);

    let out = conform(ws.root(), &["--format", "json"]);

    assert_eq!(out.status.code(), Some(1), "{}", text(&out.stderr));
    assert_eq!(
        architecture(&json_of(&out), "crates")["violations"],
        json!([{
            "rule": "layers",
            "breach": "upward",
            "from": "service.logic",
            "to": "web",
            "from_group": "service",
            "to_group": "web",
            "evidence": [
                {"source": "relation", "kind": "calls", "items": ["serve"]},
                {"source": "manifest", "table": "dependencies", "package": "web", "platform": null},
            ],
        }])
    );
}

#[test]
fn conform_fails_on_a_declared_dependency_no_code_uses() {
    let ws = scratch_copy();
    ws.append("service/Cargo.toml", "web = { path = \"../web\" }\n");

    let out = conform(ws.root(), &["--format", "json"]);

    assert_eq!(out.status.code(), Some(1), "{}", text(&out.stderr));
    assert_eq!(
        architecture(&json_of(&out), "crates")["violations"],
        json!([{
            "rule": "layers",
            "breach": "upward",
            "from": "service",
            "to": "web",
            "from_group": "service",
            "to_group": "web",
            "evidence": [
                {"source": "manifest", "table": "dependencies", "package": "web", "platform": null},
            ],
        }])
    );
}

#[test]
fn conform_fails_on_an_external_crate_not_in_the_list() {
    let ws = scratch_copy();
    ws.append(
        "domain/Cargo.toml",
        "\n[build-dependencies]\nrand = \"0.9\"\n",
    );

    let out = conform(ws.root(), &["--format", "json"]);

    assert_eq!(out.status.code(), Some(1), "{}", text(&out.stderr));
    assert_eq!(
        architecture(&json_of(&out), "crates")["violations"],
        json!([{
            "rule": "externals",
            "from": "domain",
            "from_group": "domain",
            "package": "rand",
            "evidence": [
                {"source": "manifest", "table": "build-dependencies", "package": "rand", "platform": null},
            ],
        }])
    );
}

#[test]
fn a_dev_dependency_is_never_an_edge() {
    let ws = scratch_copy();
    ws.append(
        "domain/Cargo.toml",
        "\n[dev-dependencies]\nweb = { path = \"../web\" }\ntokio = \"1\"\n",
    );

    let out = conform(ws.root(), &["--format", "json"]);

    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stdout));
}

#[test]
fn a_declared_dependency_breaking_a_rule_prints_its_table_and_package() {
    let ws = scratch_copy();
    ws.append("service/Cargo.toml", "web = { path = \"../web\" }\n");

    let stdout = text(&conform(ws.root(), &[]).stdout);

    assert!(
        stdout.starts_with("service (service) -> web (web)\n")
            && stdout.contains("\n  [dependencies] web\n"),
        "{stdout}"
    );
}

#[test]
fn a_violation_outside_an_architectures_scope_is_not_its_own() {
    let ws = scratch_copy();
    service_calls_web(&ws);

    let out = conform(ws.root(), &["--format", "json"]);

    assert_eq!(
        architecture(&json_of(&out), "service")["conforms"],
        json!(true)
    );
}

#[test]
fn a_module_that_uses_a_higher_layer_under_within_is_a_violation() {
    let ws = scratch_copy();
    logic_calls_api(&ws);

    let out = conform(ws.root(), &["--format", "json"]);

    assert_eq!(out.status.code(), Some(1), "{}", text(&out.stderr));
    let pairs: Vec<(Value, Value)> = architecture(&json_of(&out), "service")["violations"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| (v["from"].clone(), v["to"].clone()))
        .collect();
    assert_eq!(pairs, [(json!("service.logic"), json!("service.api"))]);
}

#[test]
fn a_crate_in_no_group_is_unplaced_and_fails_the_run() {
    let ws = scratch_copy();
    ws.write(
        "Cargo.toml",
        "[workspace]\nmembers = [\"web\", \"service\", \"domain\", \"extra\"]\nresolver = \"2\"\n",
    );
    ws.write(
        "extra/Cargo.toml",
        "[package]\nname = \"extra\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    ws.write("extra/src/lib.rs", "//! New.\n");

    let out = conform(ws.root(), &["--format", "json"]);

    assert_eq!(out.status.code(), Some(1), "{}", text(&out.stderr));
    assert_eq!(
        architecture(&json_of(&out), "crates")["mapping"]["unplaced"],
        json!([{"id": "extra", "kind": "container", "noun": "crate"}])
    );
}

#[test]
fn an_exception_that_excuses_nothing_fails_the_run() {
    let ws = scratch_copy();
    ws.append("asbuilt.toml",
        "\n[[conform.allow]]\narchitecture = \"service\"\nfrom = \"service.logic\"\nto = \"service.api\"\nreason = \"until the split\"\n",
    );

    let out = conform(ws.root(), &["--format", "json"]);

    assert_eq!(out.status.code(), Some(1), "{}", text(&out.stderr));
    assert_eq!(
        architecture(&json_of(&out), "service")["exceptions"],
        json!([{
            "from": "service.logic",
            "to": "service.api",
            "reason": "until the split",
            "stale": true,
            "excused": [],
        }])
    );
}

#[test]
fn violations_go_to_stdout_and_the_verdict_to_stderr() {
    let ws = scratch_copy();
    service_calls_web(&ws);

    let out = conform(ws.root(), &[]);

    assert_eq!(text(&out.stderr), "asbuilt: 1 violation of crates\n");
    let stdout = text(&out.stdout);
    assert!(
        stdout.starts_with("service.logic (service) -> web (web)\n"),
        "{stdout}"
    );
}

/// The adoption path, end to end: the entry `conform` prints, pasted
/// unedited, fails as a config error until it has a reason.
#[test]
fn a_pasted_exception_without_a_reason_is_a_config_error() {
    let ws = scratch_copy();
    logic_calls_api(&ws);
    let printed = text(&conform(ws.root(), &[]).stdout);
    let (_, paste) = printed
        .split_once(&format!("{PASTE_HEADER}\n"))
        .unwrap_or_else(|| panic!("no paste block in:\n{printed}"));
    ws.append("asbuilt.toml", &format!("\n{paste}"));

    let out = conform(ws.root(), &[]);

    let stderr = text(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{stderr}");
    assert!(
        stderr.contains(r#"from "service.logic" to "service.api""#),
        "{stderr}"
    );
}

#[test]
fn a_pasted_exception_with_a_reason_excuses_the_edge_and_lists_it() {
    let ws = scratch_copy();
    logic_calls_api(&ws);
    let printed = text(&conform(ws.root(), &[]).stdout);
    let (_, paste) = printed
        .split_once(&format!("{PASTE_HEADER}\n"))
        .unwrap_or_else(|| panic!("no paste block in:\n{printed}"));
    ws.append(
        "asbuilt.toml",
        &format!(
            "\n{}",
            paste.replace("reason = \"\"", "reason = \"retry loop\"")
        ),
    );

    let out = conform(ws.root(), &["--format", "json"]);

    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let report = json_of(&out);
    let exception = &architecture(&report, "service")["exceptions"][0];
    let excused: Vec<(Value, Value)> = exception["excused"]
        .as_array()
        .unwrap_or_else(|| panic!("no excused list in {exception:#}"))
        .iter()
        .map(|v| (v["from"].clone(), v["to"].clone()))
        .collect();
    assert_eq!(
        (&exception["stale"], excused),
        (
            &json!(false),
            vec![(json!("service.logic"), json!("service.api"))]
        )
    );
}

fn conform_error(ws: &Workspace) -> CliError {
    match commands::conform(
        ws.root(),
        None,
        Format::Text,
        &mut Vec::new(),
        &mut Vec::new(),
    ) {
        Err(e) => e,
        Ok(code) => panic!("expected an error, got exit {code}"),
    }
}

#[test]
fn conform_without_a_conform_table_is_an_error_naming_the_config() {
    let ws = scratch_copy();
    let config = ws.write("asbuilt.toml", "");
    assert!(matches!(
        conform_error(&ws),
        CliError::NoArchitecture { path } if path == config
    ));
}

#[test]
fn conform_with_a_conform_table_and_no_architecture_is_the_same_error() {
    let ws = scratch_copy();
    ws.write("asbuilt.toml", "[conform]\n");
    assert!(matches!(
        conform_error(&ws),
        CliError::NoArchitecture { .. }
    ));
}

#[test]
fn a_conform_config_error_names_the_file_it_is_in() {
    let ws = scratch_copy();
    ws.append(
        "asbuilt.toml",
        "\n[[conform.allow]]\narchitecture = \"service\"\nfrom = \"service.logic\"\nto = \"service.api\"\nreason = \"\"\n",
    );
    let config = ws.root().join("asbuilt.toml");
    assert!(matches!(
        conform_error(&ws),
        CliError::Conform { path, source }
            if path == config && matches!(*source, asbuilt_core::Error::AllowWithoutReason { .. })
    ));
}

#[test]
fn conform_without_an_architecture_exits_two() {
    let ws = scratch_copy();
    ws.write("asbuilt.toml", "");
    assert_eq!(conform(ws.root(), &[]).status.code(), Some(2));
}

#[test]
fn check_does_not_fail_on_a_broken_rule() {
    let ws = scratch_copy();
    service_calls_web(&ws);
    let broken = conform(ws.root(), &[]);
    assert_eq!(broken.status.code(), Some(1), "{}", text(&broken.stderr));
    let surveyed = run(&["survey", ws.root().to_str().unwrap()]);
    assert_eq!(
        surveyed.status.code(),
        Some(0),
        "{}",
        text(&surveyed.stderr)
    );

    let out = run(&["check", ws.root().to_str().unwrap()]);

    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
}

/// `[conform]` is read by `conform` alone; the emitted model is the same
/// with it and without it.
#[test]
fn the_conform_table_does_not_change_the_emitted_model() {
    let ws = scratch_copy();
    let surveyed = |output: &str| {
        let out = run(&["survey", ws.root().to_str().unwrap(), "-o", output]);
        assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
        std::fs::read_to_string(ws.root().join(output)).unwrap()
    };
    let with = surveyed("with.c4");
    ws.write("asbuilt.toml", "");
    assert_eq!(surveyed("without.c4"), with);
}

#[test]
fn conform_help_names_the_command_and_its_formats() {
    let out = run(&["conform", "--help"]);
    assert_eq!(out.status.code(), Some(0));
    let help = text(&out.stdout);
    assert!(
        help.contains("[conform]") && help.contains("[possible values: text, json]"),
        "{help}"
    );
}

#[test]
fn an_exception_without_a_reason_fails_survey_as_well() {
    let ws = scratch_copy();
    ws.append(
        "asbuilt.toml",
        "\n[[conform.allow]]\narchitecture = \"service\"\nfrom = \"service.logic\"\nto = \"service.api\"\nreason = \"\"\n",
    );

    let out = run(&["survey", ws.root().to_str().unwrap()]);

    assert_eq!(out.status.code(), Some(2), "{}", text(&out.stderr));
}
