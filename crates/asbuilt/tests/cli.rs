// The binary as a user runs it. Each test spawns the built `asbuilt`
// over the consumer fixture (or a scratch copy of it, when the test
// changes anything) and asserts on exit status and output.

mod common;

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use asbuilt::likec4;
use common::{GitRepo, Workspace, isolated_from_git};

fn asbuilt() -> Command {
    Command::new(env!("CARGO_BIN_EXE_asbuilt"))
}

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/consumer")
}

fn scratch_copy() -> Workspace {
    let ws = Workspace::new();
    ws.copy_from(&fixture());
    ws
}

fn run(args: &[&str]) -> Output {
    asbuilt().args(args).output().unwrap()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).replace("\r\n", "\n")
}

// Shape, not environment: the same claim holds in a dev checkout (a
// short sha follows the version) and in a tagged or crates.io build
// (nothing follows it).
#[test]
fn version_is_the_crate_version_with_at_most_a_short_sha_suffix() {
    let out = run(&["--version"]);
    assert!(out.status.success(), "status {:?}", out.status);
    let text = String::from_utf8(out.stdout).unwrap();
    let text = text.trim_end();

    let rest = text
        .strip_prefix("asbuilt ")
        .and_then(|t| t.strip_prefix(env!("CARGO_PKG_VERSION")))
        .unwrap_or_else(|| panic!("expected `asbuilt <version>...`, got {text:?}"));
    if rest.is_empty() {
        return;
    }
    let sha = rest
        .strip_prefix(" (")
        .and_then(|s| s.strip_suffix(')'))
        .unwrap_or_else(|| panic!("suffix must be ` (<sha>)`, got {rest:?}"));
    assert!(
        sha.len() >= 7 && sha.chars().all(|c| c.is_ascii_hexdigit()),
        "sha must be 7+ hex digits, got {sha:?}"
    );
}

#[test]
fn help_exits_zero_and_lists_the_subcommands() {
    let out = run(&["--help"]);
    assert!(out.status.success(), "status {:?}", out.status);
    let help = text(&out.stdout);
    assert!(help.contains("survey") && help.contains("check"), "{help}");
}

#[test]
fn survey_writes_the_model_at_the_configured_path_and_prints_nothing() {
    let ws = scratch_copy();
    std::fs::remove_dir_all(ws.root().join("docs")).unwrap();

    let out = run(&["survey", ws.root().to_str().unwrap()]);

    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert!(out.stdout.is_empty(), "{}", text(&out.stdout));
    let written = ws.root().join("docs/architecture/model.c4");
    let committed = std::fs::read_to_string(fixture().join("docs/architecture/model.c4")).unwrap();
    assert_eq!(
        std::fs::read_to_string(&written).unwrap(),
        committed.replace("\r\n", "\n"),
        "a survey from a different root must be byte-identical"
    );
}

#[test]
fn survey_writes_to_an_output_override_relative_to_the_root() {
    let ws = scratch_copy();

    let out = run(&["survey", ws.root().to_str().unwrap(), "-o", "out/m.c4"]);

    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let written = std::fs::read_to_string(ws.root().join("out/m.c4")).unwrap();
    assert!(written.contains("link ../app/src/server.rs\n"), "{written}");
}

#[test]
fn survey_with_an_absolute_output_inside_the_root_links_by_its_real_depth() {
    let ws = scratch_copy();
    let out = ws.root().join("docs/arch/m.c4");

    let result = run(&[
        "survey",
        ws.root().to_str().unwrap(),
        "-o",
        out.to_str().unwrap(),
    ]);

    assert_eq!(result.status.code(), Some(0), "{}", text(&result.stderr));
    let written = std::fs::read_to_string(&out).unwrap();
    assert!(
        written.contains("link ../../app/src/server.rs\n"),
        "{written}"
    );
}

#[test]
fn survey_reads_a_config_from_outside_the_root() {
    let ws = scratch_copy();
    let elsewhere = Workspace::new();
    let config = elsewhere.write("custom.toml", "[output]\npath = \"custom.c4\"\n");

    let out = run(&[
        "--config",
        config.to_str().unwrap(),
        "survey",
        ws.root().to_str().unwrap(),
    ]);

    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert!(ws.root().join("custom.c4").is_file());
}

#[test]
fn check_on_a_current_model_exits_zero_and_says_so() {
    let out = run(&["check", fixture().to_str().unwrap()]);

    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert_eq!(text(&out.stdout), "docs/architecture/model.c4 is current\n");
}

#[test]
fn check_defaults_to_the_current_directory() {
    let out = asbuilt()
        .arg("check")
        .current_dir(fixture())
        .output()
        .unwrap();

    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
}

#[test]
fn check_on_a_stale_model_exits_one_and_prints_the_diff() {
    let ws = scratch_copy();
    ws.write(
        "app/src/extra.rs",
        "use crate::server::Driver;\n\npub fn d() -> Driver {\n    Driver\n}\n",
    );
    let lib = ws.root().join("app/src/lib.rs");
    let mut src = std::fs::read_to_string(&lib).unwrap();
    src.push_str("pub mod extra;\n");
    std::fs::write(&lib, src).unwrap();

    let out = run(&["check", ws.root().to_str().unwrap()]);

    assert_eq!(out.status.code(), Some(1), "{}", text(&out.stderr));
    let stdout = text(&out.stdout);
    assert!(
        stdout.starts_with("--- a/docs/architecture/model.c4\n+++ b/docs/architecture/model.c4\n"),
        "{stdout}"
    );
    assert!(
        stdout.contains("\n+  app.extra -[names]-> app.server 'Driver'\n"),
        "{stdout}"
    );
    assert!(text(&out.stderr).contains("stale"), "{}", text(&out.stderr));
}

#[test]
fn check_without_a_committed_model_exits_two_naming_the_path() {
    let ws = scratch_copy();
    std::fs::remove_file(ws.root().join("docs/architecture/model.c4")).unwrap();

    let out = run(&["check", ws.root().to_str().unwrap()]);

    assert_eq!(out.status.code(), Some(2));
    let stderr = text(&out.stderr);
    assert!(
        stderr.contains("docs/architecture/model.c4") && stderr.contains("asbuilt survey"),
        "{stderr}"
    );
}

#[test]
fn a_root_without_a_supported_stack_exits_two() {
    let empty = Workspace::new();

    let out = run(&["survey", empty.root().to_str().unwrap()]);

    assert_eq!(out.status.code(), Some(2));
    assert!(
        text(&out.stderr).contains("no supported stack"),
        "{}",
        text(&out.stderr)
    );
}

#[test]
fn a_bad_externals_from_exits_two_naming_the_external_and_the_from() {
    let ws = scratch_copy();
    let config = ws.root().join("asbuilt.toml");
    let toml = std::fs::read_to_string(&config)
        .unwrap()
        .replace("app.server", "app.nope");
    std::fs::write(&config, toml).unwrap();

    let out = run(&["survey", ws.root().to_str().unwrap()]);

    assert_eq!(out.status.code(), Some(2));
    let stderr = text(&out.stderr);
    assert!(
        stderr.contains("app.nope") && stderr.contains("node_driver"),
        "{stderr}"
    );
}

#[test]
fn survey_with_a_theme_styles_the_kinds_in_the_specification_and_check_agrees() {
    let ws = scratch_copy();
    let config = ws.root().join("asbuilt.toml");
    let mut toml = std::fs::read_to_string(&config).unwrap();
    toml.push_str("\n[theme]\ncontainer = { light = \"#f0a884\", dark = \"#b5673f\" }\n");
    std::fs::write(&config, toml).unwrap();

    let out = run(&["survey", ws.root().to_str().unwrap()]);

    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let model = std::fs::read_to_string(ws.root().join("docs/architecture/model.c4")).unwrap();
    assert!(
        model.contains("  color theme_container #f0a884\n"),
        "{model}"
    );
    assert!(
        model.contains(
            "  element container {\n    style {\n      color theme_container\n    }\n  }\n"
        ),
        "{model}"
    );
    assert!(model.contains("  element process\n"), "{model}");
    let check = run(&["check", ws.root().to_str().unwrap()]);
    assert_eq!(check.status.code(), Some(0), "{}", text(&check.stderr));
}

#[test]
fn a_theme_for_a_kind_the_model_lacks_exits_two_naming_it() {
    let ws = scratch_copy();
    let config = ws.root().join("asbuilt.toml");
    let mut toml = std::fs::read_to_string(&config).unwrap();
    toml.push_str("\n[theme]\nbrowser = \"#000000\"\n");
    std::fs::write(&config, toml).unwrap();

    let out = run(&["survey", ws.root().to_str().unwrap()]);

    assert_eq!(out.status.code(), Some(2));
    let stderr = text(&out.stderr);
    assert!(
        stderr.contains("\"browser\"") && stderr.contains("process"),
        "{stderr}"
    );
}

#[test]
fn a_config_typo_exits_two_naming_the_file() {
    let ws = scratch_copy();
    ws.write("asbuilt.toml", "[rust]\ninclude_test = true\n");

    let out = run(&["survey", ws.root().to_str().unwrap()]);

    assert_eq!(out.status.code(), Some(2));
    assert!(
        text(&out.stderr).contains("asbuilt.toml"),
        "{}",
        text(&out.stderr)
    );
}

#[test]
fn check_names_an_added_module_beside_the_diff() {
    let ws = scratch_copy();
    ws.write(
        "app/src/lib.rs",
        "//! The app.\n\npub mod client;\npub mod server;\npub mod store;\n",
    );
    ws.write("app/src/store.rs", "//! Keeps state.\n");

    let out = run(&["check", ws.root().to_str().unwrap()]);

    assert_eq!(
        text(&out.stderr).lines().take(2).collect::<Vec<_>>(),
        [
            "docs/architecture/model.c4: 1 change",
            "  + module app.store"
        ]
    );
}

#[test]
fn check_of_a_model_this_release_did_not_write_says_so_instead_of_naming_changes() {
    let ws = scratch_copy();
    let model = ws.root().join("docs/architecture/model.c4");
    let text_before = std::fs::read_to_string(&model).unwrap();
    std::fs::write(
        &model,
        text_before.replacen("// GENERATED by asbuilt.", "// mine.", 1),
    )
    .unwrap();

    let out = run(&["check", ws.root().to_str().unwrap()]);

    assert_eq!(
        text(&out.stderr).lines().next(),
        Some("docs/architecture/model.c4: not a model this release wrote; see the diff")
    );
}

fn json(bytes: &[u8]) -> serde_json::Value {
    serde_json::from_slice(bytes).unwrap_or_else(|e| panic!("{e}: {}", text(bytes)))
}

#[test]
fn check_json_on_a_current_model_exits_zero_reporting_current() {
    let out = run(&["check", fixture().to_str().unwrap(), "--format", "json"]);
    assert_eq!(
        (out.status.code(), json(&out.stdout)["current"].clone()),
        (Some(0), serde_json::Value::Bool(true))
    );
}

#[test]
fn check_json_on_drift_exits_one_naming_the_change() {
    let ws = scratch_copy();
    ws.write(
        "app/src/lib.rs",
        "//! The app.\n\npub mod client;\npub mod server;\npub mod store;\n",
    );
    ws.write("app/src/store.rs", "//! Keeps state.\n");

    let out = run(&["check", ws.root().to_str().unwrap(), "--format", "json"]);

    assert_eq!(
        (out.status.code(), json(&out.stdout)["changes"].clone()),
        (
            Some(1),
            serde_json::json!([{"change": "added", "element": {"id": "app.store", "kind": "component", "noun": "module"}}])
        )
    );
}

#[test]
fn check_json_on_drift_writes_nothing_to_stderr() {
    let ws = scratch_copy();
    ws.write("app/src/store.rs", "//! Keeps state.\n");
    ws.write(
        "app/src/lib.rs",
        "//! The app.\n\npub mod client;\npub mod server;\npub mod store;\n",
    );

    let out = run(&["check", ws.root().to_str().unwrap(), "--format", "json"]);

    assert_eq!(text(&out.stderr), "");
}

#[test]
fn check_json_on_drift_carries_the_diff() {
    let ws = scratch_copy();
    ws.write("app/src/store.rs", "//! Keeps state.\n");
    ws.write(
        "app/src/lib.rs",
        "//! The app.\n\npub mod client;\npub mod server;\npub mod store;\n",
    );

    let out = run(&["check", ws.root().to_str().unwrap(), "--format", "json"]);

    let report = json(&out.stdout);
    let diff = report["diff"].as_str().unwrap_or_default();
    assert!(
        diff.starts_with("--- a/docs/architecture/model.c4\n"),
        "{report}"
    );
}

/// The committed model with a blank line added inside its model block:
/// drift no element or relation explains.
fn spaced_copy() -> Workspace {
    let ws = scratch_copy();
    let model = ws.root().join("docs/architecture/model.c4");
    let text_before = std::fs::read_to_string(&model).unwrap();
    std::fs::write(&model, text_before.replacen("model {\n", "model {\n\n", 1)).unwrap();
    ws
}

#[test]
fn check_json_on_drift_no_change_explains_is_not_current() {
    let ws = spaced_copy();

    let out = run(&["check", ws.root().to_str().unwrap(), "--format", "json"]);

    let report = json(&out.stdout);
    assert_eq!(
        (out.status.code(), &report["current"], &report["changes"]),
        (Some(1), &serde_json::json!(false), &serde_json::json!([]))
    );
}

#[test]
fn check_json_on_a_model_this_release_did_not_write_has_no_changes_to_name() {
    let ws = scratch_copy();
    let model = ws.root().join("docs/architecture/model.c4");
    let text_before = std::fs::read_to_string(&model).unwrap();
    std::fs::write(
        &model,
        text_before.replacen("// GENERATED by asbuilt.", "// mine.", 1),
    )
    .unwrap();

    let out = run(&["check", ws.root().to_str().unwrap(), "--format", "json"]);

    let report = json(&out.stdout);
    assert_eq!(
        (&report["readable"], &report["changes"]),
        (&serde_json::json!(false), &serde_json::Value::Null)
    );
}

/// The fixture with `asbuilt = "<pin>"` above its first table.
fn pinned_copy(pin: &str) -> Workspace {
    let ws = scratch_copy();
    let config = ws.root().join("asbuilt.toml");
    let toml = std::fs::read_to_string(&config).unwrap();
    std::fs::write(&config, format!("asbuilt = \"{pin}\"\n\n{toml}")).unwrap();
    ws
}

#[test]
fn check_under_a_pin_naming_this_release_passes() {
    let ws = pinned_copy(env!("CARGO_PKG_VERSION"));

    let out = run(&["check", ws.root().to_str().unwrap()]);

    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
}

/// A release other than this one. The two tests under it fail on the pin
/// alone: `check_under_a_pin_naming_this_release_passes` is the same
/// fixture with the same key, passing.
const OTHER_RELEASE: &str = "0.0.1";

#[test]
fn check_under_a_pin_naming_another_release_stops_with_exit_two_and_no_diff() {
    let ws = pinned_copy(OTHER_RELEASE);

    let out = run(&["check", ws.root().to_str().unwrap()]);

    assert_eq!(
        (out.status.code(), text(&out.stdout)),
        (Some(2), String::new())
    );
}

#[test]
fn survey_under_a_pin_naming_another_release_writes_nothing() {
    let ws = pinned_copy(OTHER_RELEASE);
    std::fs::remove_dir_all(ws.root().join("docs")).unwrap();

    let out = run(&["survey", ws.root().to_str().unwrap()]);

    assert_eq!(
        (out.status.code(), ws.root().join("docs").exists()),
        (Some(2), false)
    );
}

#[test]
fn render_rejects_a_misspelled_table_before_running_likec4() {
    let ws = scratch_copy();
    ws.write("asbuilt.toml", "[outptu]\npath = \"arch/model.c4\"\n");

    let out = without_path(&["render", ws.root().to_str().unwrap()]);

    assert_eq!(out.status.code(), Some(2));
    assert!(
        text(&out.stderr).contains("[outptu]"),
        "{}",
        text(&out.stderr)
    );
}

// The LikeC4 wrappers and the layout run without Node on the PATH: every one
// must report that `npx` could not start and exit 2, which is what
// separates a real call from a stub without needing Node at all. The
// `likec4_` tests cover the calls themselves.

fn without_path(args: &[&str]) -> Output {
    let empty = Workspace::new();
    asbuilt()
        .args(args)
        .env("PATH", empty.root())
        .output()
        .unwrap()
}

#[test]
fn validate_without_npx_exits_two_and_says_it_could_not_run() {
    let out = without_path(&["validate", fixture().to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(2), "{}", text(&out.stderr));
    assert!(
        text(&out.stderr).contains("could not run"),
        "{}",
        text(&out.stderr)
    );
}

#[test]
fn export_json_without_npx_exits_two_and_writes_nothing() {
    let ws = scratch_copy();
    let out = without_path(&["export", "json", ws.root().to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(2), "{}", text(&out.stderr));
    assert!(!ws.root().join("docs/architecture/model.json").exists());
}

#[test]
fn render_without_npx_exits_two_and_writes_no_svg() {
    let ws = scratch_copy();
    let out = without_path(&["render", ws.root().to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(2), "{}", text(&out.stderr));
    assert!(!ws.root().join("docs/architecture/views/index.svg").exists());
}

#[test]
fn render_without_npx_leaves_the_previous_render_as_it_was() {
    let ws = scratch_copy();
    let dot_text = "digraph { graph [likec4_viewId=index]; }";
    let dot = ws.write("docs/architecture/views/index.dot", dot_text);
    let svg = ws.write("docs/architecture/views/index.svg", "<svg/>");

    let out = without_path(&["render", ws.root().to_str().unwrap()]);

    assert_eq!(out.status.code(), Some(2), "{}", text(&out.stderr));
    assert!(text(&out.stderr).contains("npx"), "{}", text(&out.stderr));
    assert_eq!(std::fs::read_to_string(&svg).unwrap(), "<svg/>");
    assert_eq!(std::fs::read_to_string(&dot).unwrap(), dot_text);
    assert!(
        !ws.root()
            .join("docs/architecture/views/.asbuilt-render")
            .exists()
    );
}

#[test]
fn render_without_npx_into_a_new_directory_leaves_no_directory() {
    let ws = scratch_copy();
    let out = without_path(&["render", ws.root().to_str().unwrap(), "-o", "fresh"]);
    assert_eq!(out.status.code(), Some(2), "{}", text(&out.stderr));
    assert!(!ws.root().join("fresh").exists());
}

// `asbuilt docs` without Node: `--no-render` reuses whatever SVGs exist
// and the pages are proven here; the `likec4_docs_*` test covers the
// rendering path.

/// A directory holding an `npx` that exits 1, to put first on the PATH:
/// the survey (cargo) still works, a render cannot, and it fails at once
/// rather than fetching LikeC4. Every `docs` test runs with it so a docs
/// that ignored `--no-render` would exit 2 in milliseconds on any machine.
fn fake_npx() -> Workspace {
    let bin = Workspace::new();
    let fake = if cfg!(windows) { "npx.cmd" } else { "npx" };
    let script = if cfg!(windows) {
        "@echo off\r\nexit /b 1\r\n"
    } else {
        "#!/bin/sh\nexit 1\n"
    };
    let path = bin.write(fake, script);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    bin
}

fn path_with(first: &Path) -> String {
    format!(
        "{}{}{}",
        first.display(),
        if cfg!(windows) { ";" } else { ":" },
        std::env::var("PATH").unwrap_or_default()
    )
}

fn docs_run(ws: &Workspace, extra: &[&str]) -> Output {
    let bin = fake_npx();
    let mut args = vec!["docs", ws.root().to_str().unwrap(), "--no-render"];
    args.extend_from_slice(extra);
    asbuilt()
        .args(&args)
        .env("PATH", path_with(bin.root()))
        .output()
        .unwrap()
}

#[test]
fn docs_no_render_writes_the_tree_with_placeholders_and_names_the_missing_views() {
    let ws = scratch_copy();

    let out = docs_run(&ws, &["-o", "out"]);

    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let root = ws.root().join("out");
    for file in [
        "index.html",
        "style.css",
        "theme.css",
        "theme.js",
        "viewer.css",
        "viewer.js",
        "containers/app.html",
        "containers/e2e.html",
    ] {
        assert!(root.join(file).is_file(), "missing {file}");
    }
    assert!(!root.join("views.html").exists());
    let stderr = text(&out.stderr);
    for view in ["index", "view_app", "view_e2e"] {
        assert!(
            stderr.contains(&format!("no SVG for view {view} (views/{view}.svg)")),
            "{stderr}"
        );
    }
    assert!(stderr.contains("wrote 8 pages to"), "{stderr}");
    let index = std::fs::read_to_string(root.join("index.html")).unwrap();
    assert!(
        index.contains("No diagram for <code>index</code>"),
        "{index}"
    );
    assert!(index.contains("href=\"containers/app.html\""), "{index}");
    assert!(index.contains("<tr id=\"node_driver\">"), "{index}");
}

#[test]
fn docs_no_viewer_leaves_out_the_viewer_and_its_script() {
    let ws = scratch_copy();

    let out = docs_run(&ws, &["-o", "out", "--no-viewer"]);

    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert!(!ws.root().join("out/viewer.js").exists());
    assert!(!ws.root().join("out/viewer.css").exists());
    let index = std::fs::read_to_string(ws.root().join("out/index.html")).unwrap();
    assert!(!index.contains("viewer.js"), "{index}");
    assert!(!index.contains("viewer.css"), "{index}");
}

#[test]
fn docs_no_viewer_removes_an_earlier_viewer_script() {
    let ws = scratch_copy();
    assert_eq!(docs_run(&ws, &["-o", "out"]).status.code(), Some(0));
    assert!(ws.root().join("out/viewer.js").is_file());

    let out = docs_run(&ws, &["-o", "out", "--no-viewer"]);

    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert!(!ws.root().join("out/viewer.js").exists());
}

#[test]
fn docs_viewer_off_in_the_config_leaves_out_the_viewer_and_its_script() {
    let ws = scratch_copy();
    let config = ws.root().join("asbuilt.toml");
    let mut toml = std::fs::read_to_string(&config).unwrap();
    toml.push_str("\n[docs]\nviewer = false\n");
    std::fs::write(&config, toml).unwrap();

    let out = docs_run(&ws, &["-o", "out"]);

    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert!(!ws.root().join("out/viewer.js").exists());
}

#[test]
fn docs_no_render_copies_the_svgs_render_left_and_not_the_dot_files() {
    let ws = scratch_copy();
    ws.write(
        "docs/architecture/views/index.svg",
        "<svg xmlns=\"http://www.w3.org/2000/svg\"/>",
    );
    ws.write("docs/architecture/views/index.dot", "digraph {}");

    let out = docs_run(&ws, &["-o", "out"]);

    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let copied = ws.root().join("out/views/index.svg");
    assert_eq!(
        std::fs::read_to_string(&copied).unwrap(),
        "<svg xmlns=\"http://www.w3.org/2000/svg\"/>"
    );
    assert!(!ws.root().join("out/views/index.dot").exists());
    let stderr = text(&out.stderr);
    assert!(!stderr.contains("no SVG for view index "), "{stderr}");
    assert!(stderr.contains("no SVG for view view_app "), "{stderr}");
    let index = std::fs::read_to_string(ws.root().join("out/index.html")).unwrap();
    assert!(index.contains("<img src=\"views/index.svg\""), "{index}");
}

/// The fixture with a curated view `whole`, rendered (as are the
/// generated views), and `[[docs.diff]]` naming `view` from `from`.
fn with_a_diff_of(ws: &Workspace, view: &str, from: &str) {
    with_curated_views(ws, &["whole"]);
    ws.append("asbuilt.toml", &diff_entry(view, from));
}

/// A `[[docs.diff]]` entry naming `view` from `from`, to append to
/// `asbuilt.toml`.
fn diff_entry(view: &str, from: &str) -> String {
    format!("\n[[docs.diff]]\nview = \"{view}\"\nfrom = \"{from}\"\n")
}

/// The fixture with the curated views `views`, each rendered, as are the
/// generated views.
fn with_curated_views(ws: &Workspace, views: &[&str]) {
    let declared: String = views
        .iter()
        .map(|view| format!("  view {view} {{\n    include *\n  }}\n"))
        .collect();
    ws.write(
        "docs/architecture/views.c4",
        &format!("views {{\n{declared}}}\n"),
    );
    for rendered in ["index", "view_app", "view_e2e"].iter().chain(views) {
        ws.write(
            &format!("docs/architecture/views/{rendered}.svg"),
            "<svg xmlns=\"http://www.w3.org/2000/svg\"/>",
        );
    }
}

#[test]
#[cfg(unix)]
fn docs_fails_on_a_diff_of_a_view_no_curated_file_declares() {
    let repo = fixture_repo();
    with_a_diff_of(repo.workspace(), "nope", "HEAD");

    let out = docs_in(repo.root(), &fake_likec4(Diffs::Draw), &[]);

    assert_refused(&out, repo.root(), "`nope`");
}

#[test]
fn docs_no_render_does_not_refuse_a_diff_of_a_view_nothing_has_drawn() {
    let repo = repo_with_a_module();
    let renders = repo.root().join("docs/architecture/views");
    std::fs::remove_dir_all(&renders).unwrap();

    let out = docs_in(repo.root(), &fake_npx(), &["--no-render"]);

    let stderr = text(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{stderr}");
    assert!(stderr.contains("view whole since HEAD"), "{stderr}");
}

#[test]
fn docs_fails_on_a_diff_from_a_revision_git_cannot_resolve() {
    let repo = fixture_repo();
    with_a_diff_of(repo.workspace(), "whole", "no-such-tag");

    let out = docs_in(repo.root(), &fake_npx(), &["--no-render"]);

    assert_refused(&out, repo.root(), "`no-such-tag`");
}

/// A repository whose first commit holds `model` (or nothing) as the
/// model, then the fixture in the working tree with a diff of `whole`
/// from that commit; with the commit's SHA.
fn repo_whose_model_was(model: Option<&str>) -> (GitRepo, String) {
    let repo = GitRepo::new();
    if let Some(model) = model {
        repo.workspace().write("docs/architecture/model.c4", model);
    }
    let commit = repo.commit_all("before the fixture");
    repo.workspace().copy_from(&fixture());
    with_a_diff_of(repo.workspace(), "whole", &commit);
    (repo, commit)
}

#[test]
fn docs_draws_every_element_as_added_since_a_revision_with_no_model() {
    let (repo, _) = repo_whose_model_was(None);
    leave_a_drawing(&repo, "app", "app");

    let out = docs_in(repo.root(), &fake_npx(), &["--no-render"]);

    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let views = views_page(repo.root());
    assert!(
        views.contains("class=\"node c4-k-container asbuilt-added\">\n<title>app"),
        "{views}"
    );
}

#[test]
fn docs_fails_on_a_diff_from_a_revision_whose_model_asbuilt_did_not_write() {
    let (repo, commit) = repo_whose_model_was(Some("model {\n}\n"));

    let out = docs_in(repo.root(), &fake_npx(), &["--no-render"]);

    assert_refused(&out, repo.root(), &format!("`{commit}`"));
}

#[test]
fn docs_fails_on_a_diff_from_a_model_it_cannot_combine_with_the_working_tree_s() {
    let model = std::fs::read_to_string(fixture().join("docs/architecture/model.c4"))
        .unwrap()
        .replace(
            "app.client -[calls]-> app.server",
            "app.server -[draws]-> app.client",
        );
    let (repo, commit) = repo_whose_model_was(Some(&model));

    let out = docs_in(repo.root(), &fake_npx(), &["--no-render"]);

    assert_refused(&out, repo.root(), &format!("`{commit}`"));
}

#[test]
fn docs_fails_on_a_diff_of_a_model_outside_the_root() {
    let repo = GitRepo::new();
    repo.workspace().copy_into(&fixture(), "sub");
    repo.workspace().append(
        "sub/asbuilt.toml",
        "\n[output]\npath = \"../model.c4\"\n\n[[docs.diff]]\nview = \"whole\"\nfrom = \"HEAD\"\n",
    );
    let sub = repo.root().join("sub");
    survey_and_commit(&repo, &sub, "the fixture under sub, its model beside it");

    let out = docs_in(&sub, &fake_npx(), &["--no-render"]);

    assert_refused(&out, &sub, "model.c4");
}

/// The fixture committed with a curated view `whole` and a diff of it
/// from `HEAD`, then `app.store` added and surveyed.
fn repo_with_a_module() -> GitRepo {
    repo_with_a_module_and(&["whole"])
}

/// The fixture committed with the curated view `whole` and a
/// `[[docs.diff]]` of each of `diffs` from `HEAD`, then a module added
/// and surveyed.
fn repo_with_a_module_and(diffs: &[&str]) -> GitRepo {
    let repo = fixture_repo();
    with_curated_views(repo.workspace(), &["whole"]);
    for view in diffs {
        repo.workspace()
            .append("asbuilt.toml", &diff_entry(view, "HEAD"));
    }
    repo.commit_all("a curated view");
    add_a_store_module(repo.workspace(), "");
    survey_ok(repo.root());
    repo
}

/// [`repo_with_a_module`] with the module committed, then removed again
/// and surveyed.
fn repo_with_a_module_removed() -> GitRepo {
    let repo = repo_with_a_module();
    repo.commit_all("add a store module");
    repo.workspace().write(
        "app/src/lib.rs",
        "//! The app.\n\npub mod client;\npub mod server;\n",
    );
    std::fs::remove_file(repo.root().join("app/src/store.rs")).unwrap();
    survey_ok(repo.root());
    repo
}

fn survey_ok(root: &Path) {
    let out = run(&["survey", root.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
}

/// Exit 2, `stderr` naming `names`, and no tree written under `root`.
fn assert_refused(out: &Output, root: &Path, names: &str) {
    let stderr = text(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{stderr}");
    assert!(stderr.contains(names), "{stderr}");
    assert!(!root.join("out").exists(), "wrote the tree");
}

/// The Curated views page `docs` wrote under `root`.
fn views_page(root: &Path) -> String {
    std::fs::read_to_string(root.join("out/views.html")).unwrap()
}

/// A drawing of `whole` where `docs --no-render` looks for one: one
/// node titled `title`, drawn from the element `likec4_id`.
fn leave_a_drawing(repo: &GitRepo, title: &str, likec4_id: &str) {
    leave_a_drawing_with(repo, &[], title, likec4_id);
}

/// [`leave_a_drawing`] where `docs --no-render` with `extra` looks.
fn leave_a_drawing_with(repo: &GitRepo, extra: &[&str], title: &str, likec4_id: &str) {
    let drawing = where_docs_looks_for_whole_with(repo, extra);
    repo.workspace().write(
        &format!("{drawing}/whole.svg"),
        &format!("<svg width=\"10pt\" height=\"10pt\" viewBox=\"0 0 10 10\" xmlns=\"http://www.w3.org/2000/svg\">\n<g id=\"node1\" class=\"node\">\n<title>{title}</title>\n<polygon fill=\"#3b82f6\" points=\"0,0 1,1\"/>\n</g>\n</svg>\n"),
    );
    repo.workspace().write(
        &format!("{drawing}/whole.dot"),
        &format!("digraph {{\n    graph [likec4_viewId=whole];\n    {title} [likec4_id=\"{likec4_id}\"];\n}}\n"),
    );
}

fn docs_in(root: &Path, npx: &Workspace, extra: &[&str]) -> Output {
    isolated_from_git(&mut asbuilt())
        .args(["docs", root.to_str().unwrap(), "-o", "out"])
        .args(extra)
        .env("PATH", path_with(npx.root()))
        .output()
        .unwrap()
}

/// The keys of the drawings `docs --no-render` looks for, as its
/// warnings name them (`views/diff/<key>/<view>.svg`), sorted.
fn keys_docs_looks_for(repo: &GitRepo) -> Vec<String> {
    keys_docs_looks_for_with(repo, &[])
}

/// [`keys_docs_looks_for`], with `extra` after `--no-render`.
fn keys_docs_looks_for_with(repo: &GitRepo, extra: &[&str]) -> Vec<String> {
    let args: Vec<&str> = ["--no-render"].iter().chain(extra).copied().collect();
    let out = docs_in(repo.root(), &fake_npx(), &args);
    let stderr = text(&out.stderr);
    let mut keys: Vec<String> = drawings_named(&stderr)
        .into_iter()
        .map(|(key, _)| key.to_string())
        .collect();
    assert!(!keys.is_empty(), "no drawing named: {stderr}");
    keys.sort();
    keys
}

/// Each drawing `stderr` names as `views/diff/<key>/<view>.svg`, as its
/// key and view.
fn drawings_named(stderr: &str) -> Vec<(&str, &str)> {
    stderr
        .split("views/diff/")
        .skip(1)
        .filter_map(|rest| rest.split_once(".svg"))
        .filter_map(|(path, _)| path.split_once('/'))
        .collect()
}

/// Where `docs --no-render` looks for the drawing of `whole`.
fn where_docs_looks_for_whole(repo: &GitRepo) -> String {
    where_docs_looks_for_whole_with(repo, &[])
}

/// [`where_docs_looks_for_whole`], with `extra` after `--no-render`.
fn where_docs_looks_for_whole_with(repo: &GitRepo, extra: &[&str]) -> String {
    format!(
        "docs/architecture/views/diff/{}",
        keys_docs_looks_for_with(repo, extra)[0]
    )
}

#[test]
fn docs_diff_from_draws_a_curated_view_as_a_diff_from_that_revision() {
    let repo = repo_with_a_module_and(&[]);
    let diff_from = ["--diff-from", "HEAD"];
    leave_a_drawing_with(&repo, &diff_from, "store", "app.store");

    let out = docs_in(
        repo.root(),
        &fake_npx(),
        &["--no-render", diff_from[0], diff_from[1]],
    );

    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let views = views_page(repo.root());
    assert!(
        views.contains("asbuilt-added\">\n<title>app.store"),
        "{views}"
    );
}

#[test]
fn docs_diff_from_draws_every_curated_view() {
    let repo = fixture_repo();
    with_curated_views(repo.workspace(), &["parts", "whole"]);

    let out = docs_in(
        repo.root(),
        &fake_npx(),
        &["--no-render", "--diff-from", "HEAD"],
    );

    let stderr = text(&out.stderr);
    let mut drawn: Vec<&str> = drawings_named(&stderr)
        .into_iter()
        .map(|(_, view)| view)
        .collect();
    drawn.sort_unstable();
    assert_eq!(
        (out.status.code(), drawn, stderr.contains("draws nothing")),
        (Some(0), vec!["parts", "whole"], false),
        "{stderr}"
    );
}

#[test]
#[cfg(unix)]
fn docs_diff_from_renders_the_drawing_of_its_revision() {
    let repo = repo_with_a_module_and(&[]);
    let diff_from = ["--diff-from", "HEAD"];

    let out = docs_in(repo.root(), &fake_likec4(Diffs::Draw), &diff_from);

    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert_eq!(
        drawings_left(&repo),
        keys_docs_looks_for_with(&repo, &diff_from)
    );
}

#[test]
#[cfg(unix)]
fn docs_diff_from_with_no_curated_view_renders_no_diff() {
    let repo = fixture_repo();

    let out = docs_in(
        repo.root(),
        &fake_likec4(Diffs::Fail),
        &["--diff-from", "HEAD"],
    );

    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
}

#[test]
fn docs_diff_from_draws_in_place_of_the_declared_diffs() {
    let repo = fixture_repo();
    with_a_diff_of(repo.workspace(), "whole", "no-such-tag");

    let out = docs_in(
        repo.root(),
        &fake_npx(),
        &["--no-render", "--diff-from", "HEAD"],
    );

    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
}

#[test]
fn docs_fails_on_a_diff_from_flag_git_cannot_resolve() {
    let repo = fixture_repo();
    with_curated_views(repo.workspace(), &["whole"]);

    let out = docs_in(
        repo.root(),
        &fake_npx(),
        &["--no-render", "--diff-from", "no-such-tag"],
    );

    assert_refused(&out, repo.root(), "`no-such-tag`");
}

#[test]
fn docs_diff_from_with_no_curated_view_says_it_draws_nothing() {
    let repo = fixture_repo();

    let out = docs_in(
        repo.root(),
        &fake_npx(),
        &["--no-render", "--diff-from", "HEAD"],
    );

    let stderr = text(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{stderr}");
    assert!(
        stderr.lines().any(|line| line.contains("--diff-from HEAD")),
        "{stderr}"
    );
}

#[test]
fn docs_no_render_draws_a_diff_from_the_drawing_an_earlier_run_left() {
    let repo = repo_with_a_module();
    leave_a_drawing(&repo, "store", "app.store");

    let out = docs_in(repo.root(), &fake_npx(), &["--no-render"]);

    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let views = views_page(repo.root());
    assert!(
        views.contains("asbuilt-added\">\n<title>app.store"),
        "{views}"
    );
}

#[test]
fn docs_no_render_draws_a_module_removed_since_as_its_kind() {
    let repo = repo_with_a_module_removed();
    leave_a_drawing(&repo, "store", "app.store");

    let out = docs_in(repo.root(), &fake_npx(), &["--no-render"]);

    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let views = views_page(repo.root());
    assert!(
        views.contains("class=\"node c4-k-component asbuilt-removed\">\n<title>app.store"),
        "{views}"
    );
}

#[test]
fn docs_no_render_does_not_reuse_a_drawing_of_other_models() {
    let repo = repo_with_a_module();
    let drawing = where_docs_looks_for_whole(&repo);
    repo.workspace().append(
        "app/src/store.rs",
        "\npub fn keep() {\n    crate::server::spawn();\n}\n",
    );
    survey_ok(repo.root());

    assert_ne!(where_docs_looks_for_whole(&repo), drawing);
}

#[test]
fn docs_no_render_names_a_diff_it_has_no_drawing_for() {
    let repo = repo_with_a_module();

    let out = docs_in(repo.root(), &fake_npx(), &["--no-render"]);

    let stderr = text(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{stderr}");
    assert!(
        stderr.contains("no SVG for view whole since HEAD (views/diff/"),
        "{stderr}"
    );
    assert!(
        stderr.contains("whole.svg); run `asbuilt docs` without --no-render"),
        "{stderr}"
    );
}

/// What [`fake_likec4`] does with a model in a diff's scratch directory.
#[cfg(unix)]
#[derive(Clone, Copy, PartialEq)]
enum Diffs {
    /// Render it as it renders any other: nothing.
    Draw,
    /// Fail.
    Fail,
}

/// An `npx` that renders nothing and succeeds (`export json` writes an
/// empty export to the path after `-o`), except as `diffs` says; each
/// call's arguments are appended to `calls` beside it.
#[cfg(unix)]
fn fake_likec4(diffs: Diffs) -> Workspace {
    use std::os::unix::fs::PermissionsExt;
    let bin = Workspace::new();
    let fail = if diffs == Diffs::Fail {
        "case \"$*\" in *asbuilt-diff-*) exit 1;; esac\n"
    } else {
        ""
    };
    let path = bin.write(
        "npx",
        &format!("#!/bin/sh\necho \"$*\" >> \"$(dirname \"$0\")/calls\"\n{fail}prev=\nfor arg in \"$@\"; do\n  [ \"$prev\" = -o ] && out=$arg\n  prev=$arg\ndone\ncase \"$*\" in *' export json '*) printf '{{}}' > \"$out\";; esac\nexit 0\n"),
    );
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    bin
}

/// The names under `docs/architecture/views/diff`, sorted.
fn drawings_left(repo: &GitRepo) -> Vec<String> {
    let mut left: Vec<String> = std::fs::read_dir(repo.root().join("docs/architecture/views/diff"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    left.sort();
    left
}

#[test]
#[cfg(unix)]
fn docs_removes_a_drawing_no_entry_uses_and_nothing_else_there() {
    let repo = repo_with_a_module();
    let key = keys_docs_looks_for(&repo).remove(0);
    repo.workspace().write(
        "docs/architecture/views/diff/0123456789abcdef/whole.svg",
        "<svg/>",
    );
    repo.workspace()
        .write("docs/architecture/views/diff/notes/kept.txt", "kept");
    // All hex, but not a key's length.
    repo.workspace()
        .write("docs/architecture/views/diff/beef/kept.txt", "kept");

    let out = docs_in(repo.root(), &fake_likec4(Diffs::Draw), &[]);

    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let mut kept = vec!["beef".to_string(), key, "notes".to_string()];
    kept.sort();
    assert_eq!(drawings_left(&repo), kept);
}

#[test]
#[cfg(unix)]
fn docs_keeps_the_drawing_of_every_entry() {
    let repo = repo_with_a_module_removed();
    repo.workspace()
        .append("asbuilt.toml", &diff_entry("whole", "HEAD~1"));
    let keys = keys_docs_looks_for(&repo);
    assert_eq!(keys.len(), 2, "{keys:?}");

    let out = docs_in(repo.root(), &fake_likec4(Diffs::Draw), &[]);

    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert_eq!(drawings_left(&repo), keys);
}

#[test]
fn docs_no_render_removes_no_drawing() {
    let repo = repo_with_a_module();
    repo.workspace().write(
        "docs/architecture/views/diff/0123456789abcdef/whole.svg",
        "<svg/>",
    );

    let out = docs_in(repo.root(), &fake_npx(), &["--no-render"]);

    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert_eq!(drawings_left(&repo), vec!["0123456789abcdef".to_string()]);
}

#[test]
#[cfg(unix)]
fn docs_says_when_the_render_of_a_diff_did_not_draw_its_view() {
    let repo = repo_with_a_module();

    let out = docs_in(repo.root(), &fake_likec4(Diffs::Draw), &[]);

    let stderr = text(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{stderr}");
    let line = stderr
        .lines()
        .find(|line| line.contains("views/diff/") && line.contains("/whole.svg"))
        .unwrap_or_else(|| panic!("no line names the drawing: {stderr}"));
    assert!(!line.contains("--no-render"), "{line}");
}

#[test]
#[cfg(unix)]
fn docs_renders_a_drawing_two_entries_share_once() {
    let repo = repo_with_a_module();
    repo.commit_all("add a store module");
    repo.workspace()
        .append("asbuilt.toml", &diff_entry("whole", "HEAD~1"));
    let keys = keys_docs_looks_for(&repo);
    assert_eq!(keys[0], keys[1], "the two entries draw one drawing");
    let npx = fake_likec4(Diffs::Draw);

    let out = docs_in(repo.root(), &npx, &[]);

    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let calls = std::fs::read_to_string(npx.root().join("calls")).unwrap();
    let renders = calls
        .lines()
        .filter(|call| call.contains("gen dot") && call.contains("asbuilt-diff-"))
        .count();
    assert_eq!(renders, 1, "{calls}");
}

#[test]
#[cfg(unix)]
fn docs_with_no_diff_removes_every_drawing() {
    let ws = scratch_copy();
    let drawing = "docs/architecture/views/diff/0123456789abcdef";
    ws.write(&format!("{drawing}/whole.svg"), "<svg/>");

    let out = docs_in(ws.root(), &fake_likec4(Diffs::Draw), &[]);

    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert!(!ws.root().join(drawing).exists(), "kept {drawing}");
}

#[test]
fn docs_names_a_revision_git_cannot_resolve_before_it_renders() {
    let repo = fixture_repo();
    with_a_diff_of(repo.workspace(), "whole", "no-such-tag");

    let out = docs_in(repo.root(), &fake_npx(), &[]);

    assert_refused(&out, repo.root(), "`no-such-tag`");
}

#[test]
fn docs_no_render_names_a_diff_of_a_view_the_page_does_not_draw() {
    let repo = repo_with_a_module();
    repo.workspace()
        .append("asbuilt.toml", &diff_entry("view_app", "HEAD"));
    let drawing = repo.root().join(where_docs_looks_for_whole(&repo));
    leave_a_drawing(&repo, "store", "app.store");
    std::fs::copy(drawing.join("whole.svg"), drawing.join("view_app.svg")).unwrap();

    let out = docs_in(repo.root(), &fake_npx(), &["--no-render"]);

    let stderr = text(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{stderr}");
    assert!(stderr.contains("view_app"), "{stderr}");
}

#[test]
#[cfg(unix)]
fn docs_fails_when_a_diff_cannot_be_drawn_and_writes_no_tree() {
    let repo = repo_with_a_module();

    let out = docs_in(repo.root(), &fake_likec4(Diffs::Fail), &[]);

    assert_refused(&out, repo.root(), "asbuilt-diff-");
}

#[test]
fn docs_into_the_model_directory_writes_beside_the_model_and_keeps_its_renders() {
    let ws = scratch_copy();
    let svg = ws.write("docs/architecture/views/index.svg", "<svg/>");

    for _ in 0..2 {
        let out = docs_run(&ws, &["-o", "docs/architecture"]);
        assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
        assert_eq!(std::fs::read_to_string(&svg).unwrap(), "<svg/>");
        assert!(ws.root().join("docs/architecture/index.html").is_file());
        assert!(ws.root().join("docs/architecture/model.c4").is_file());
    }
}

#[test]
fn docs_writes_beside_files_it_does_not_own_without_force() {
    let ws = scratch_copy();
    ws.write("out/.gitkeep", "");
    ws.write("out/notes.txt", "mine");

    let out = docs_run(&ws, &["-o", "out"]);

    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert!(ws.root().join("out/index.html").is_file());
    assert!(ws.root().join("out/.gitkeep").is_file());
    assert_eq!(
        std::fs::read_to_string(ws.root().join("out/notes.txt")).unwrap(),
        "mine"
    );
}

#[test]
fn docs_refuses_to_replace_an_index_it_did_not_write_and_names_the_flag() {
    let ws = scratch_copy();
    ws.write("out/index.html", "<html>host</html>");

    let out = docs_run(&ws, &["-o", "out"]);

    assert_eq!(out.status.code(), Some(2), "{}", text(&out.stderr));
    let stderr = text(&out.stderr);
    assert!(stderr.contains("--force"), "{stderr}");
    assert!(stderr.contains("did not write"), "{stderr}");
    assert_eq!(
        std::fs::read_to_string(ws.root().join("out/index.html")).unwrap(),
        "<html>host</html>"
    );
}

#[test]
fn docs_refuses_before_rendering() {
    let ws = scratch_copy();
    ws.write("out/index.html", "<html>host</html>");
    let bin = fake_npx();

    let out = asbuilt()
        .args(["docs", ws.root().to_str().unwrap(), "-o", "out"])
        .env("PATH", path_with(bin.root()))
        .output()
        .unwrap();

    assert_eq!(out.status.code(), Some(2), "{}", text(&out.stderr));
    let stderr = text(&out.stderr);
    assert!(stderr.contains("--force"), "{stderr}");
    assert!(!stderr.contains("npx"), "{stderr}");
}

#[test]
fn docs_with_a_failing_render_keeps_the_previous_tree() {
    let ws = scratch_copy();
    assert_eq!(docs_run(&ws, &["-o", "out"]).status.code(), Some(0));
    let bin = fake_npx();

    let out = asbuilt()
        .args(["docs", ws.root().to_str().unwrap(), "-o", "out"])
        .env("PATH", path_with(bin.root()))
        .output()
        .unwrap();

    assert_eq!(out.status.code(), Some(2), "{}", text(&out.stderr));
    assert!(ws.root().join("out/index.html").is_file());
    assert!(ws.root().join("out/containers/app.html").is_file());
}

#[test]
fn docs_force_replaces_the_tree_s_own_file_names_and_keeps_the_rest() {
    let ws = scratch_copy();
    ws.write("out/index.html", "<html>host</html>");
    ws.write("out/404.html", "not found");
    ws.write("out/containers/old.html", "host");

    let out = docs_run(&ws, &["-o", "out", "--force"]);

    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let index = std::fs::read_to_string(ws.root().join("out/index.html")).unwrap();
    assert!(
        index.contains(&format!(
            "content=\"asbuilt docs {}",
            env!("CARGO_PKG_VERSION")
        )),
        "{index}"
    );
    assert_eq!(
        std::fs::read_to_string(ws.root().join("out/404.html")).unwrap(),
        "not found"
    );
    assert!(!ws.root().join("out/containers/old.html").exists());
}

#[test]
fn docs_replaces_a_tree_whose_generator_meta_names_no_release() {
    let ws = scratch_copy();
    ws.write(
        "out/index.html",
        "<meta name=\"generator\" content=\"asbuilt docs\">",
    );

    let out = docs_run(&ws, &["-o", "out"]);

    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
}

#[test]
fn docs_run_twice_removes_what_the_first_run_wrote_and_nothing_else() {
    let ws = scratch_copy();
    assert_eq!(docs_run(&ws, &["-o", "out"]).status.code(), Some(0));
    // What a renamed crate and a dropped curated view would leave behind,
    // and a host's own page and placeholder beside the tree.
    ws.write("out/containers/old.html", "stale");
    ws.write("out/views.html", "stale");
    ws.write("out/views/stale.svg", "<svg/>");
    ws.write("out/extra.html", "host");
    ws.write("out/.gitkeep", "");

    let out = docs_run(&ws, &["-o", "out"]);

    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let root = ws.root().join("out");
    assert!(!root.join("containers/old.html").exists());
    assert!(!root.join("views.html").exists());
    assert!(!root.join("views/stale.svg").exists());
    assert_eq!(
        std::fs::read_to_string(root.join("extra.html")).unwrap(),
        "host"
    );
    assert!(root.join(".gitkeep").is_file());
    assert!(root.join("containers/app.html").is_file());
}

#[test]
fn docs_without_the_scheme_toggle_writes_no_script_and_removes_an_earlier_one() {
    let ws = scratch_copy();
    assert_eq!(docs_run(&ws, &["-o", "out"]).status.code(), Some(0));
    assert!(ws.root().join("out/theme.js").is_file());

    let out = docs_run(&ws, &["-o", "out", "--no-scheme-toggle"]);

    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert!(!ws.root().join("out/theme.js").exists());
    let index = std::fs::read_to_string(ws.root().join("out/index.html")).unwrap();
    assert!(!index.contains("theme.js"), "{index}");
    assert!(!index.contains("class=\"scheme\""), "{index}");
}

#[test]
fn docs_color_scheme_comes_from_the_flag_over_the_config() {
    let ws = scratch_copy();
    let config = ws.root().join("asbuilt.toml");
    let mut toml = std::fs::read_to_string(&config).unwrap();
    toml.push_str("\n[docs]\ncolor_scheme = \"light\"\nscheme_toggle = false\n");
    std::fs::write(&config, toml).unwrap();

    let configured = docs_run(&ws, &["-o", "configured"]);
    assert_eq!(
        configured.status.code(),
        Some(0),
        "{}",
        text(&configured.stderr)
    );
    let index = std::fs::read_to_string(ws.root().join("configured/index.html")).unwrap();
    assert!(
        index.contains("<html lang=\"en\" data-theme=\"light\">"),
        "{index}"
    );
    assert!(!ws.root().join("configured/theme.js").exists());

    let flagged = docs_run(&ws, &["-o", "flagged", "--color-scheme", "dark"]);
    assert_eq!(flagged.status.code(), Some(0), "{}", text(&flagged.stderr));
    let index = std::fs::read_to_string(ws.root().join("flagged/index.html")).unwrap();
    assert!(
        index.contains("<html lang=\"en\" data-theme=\"dark\">"),
        "{index}"
    );
}

#[test]
fn docs_rejects_a_color_scheme_it_does_not_know_naming_the_three() {
    let ws = scratch_copy();
    let out = docs_run(&ws, &["-o", "out", "--color-scheme", "sepia"]);
    assert_eq!(out.status.code(), Some(2), "{}", text(&out.stderr));
    let stderr = text(&out.stderr);
    assert!(
        stderr.contains("sepia") && stderr.contains("system, light or dark"),
        "{stderr}"
    );
}

#[test]
fn docs_inlines_a_view_whose_dot_likec4_wrote() {
    let ws = scratch_copy();
    ws.write(
        "docs/architecture/views/index.svg",
        "<svg viewBox=\"0 0 1 1\" xmlns=\"http://www.w3.org/2000/svg\"><g id=\"node1\" class=\"node\"><title>app</title></g></svg>",
    );
    ws.write(
        "docs/architecture/views/index.dot",
        "digraph {\n    graph [likec4_viewId=index];\n    app [likec4_id=app];\n}\n",
    );

    let out = docs_run(&ws, &["-o", "out"]);

    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let index = std::fs::read_to_string(ws.root().join("out/index.html")).unwrap();
    assert!(index.contains("data-view=\"index\""), "{index}");
    assert!(
        index.contains("<g id=\"index-node1\" class=\"node c4-k-container\">"),
        "{index}"
    );
}

/// The `index` view's `.dot`, with an edge for each of the model's two
/// relations between top-level elements.
const TWO_EDGE_DOT: &str = "digraph {\n    graph [likec4_viewId=index];\n    app [likec4_id=app];\n    e2e [likec4_id=e2e];\n    driver [likec4_id=node_driver];\n    app -> driver [likec4_id=a];\n    e2e -> app [likec4_id=b];\n}\n";

/// A consumer whose `index` view is rendered as [`TWO_EDGE_DOT`], with
/// `record` as the render's record of drawn relations.
fn two_edge_index(record: &str) -> Workspace {
    let ws = scratch_copy();
    let node = |n: &str| format!("<g class=\"node\"><title>{n}</title></g>");
    let edge = |a: &str, b: &str| format!("<g class=\"edge\"><title>{a}&#45;&gt;{b}</title></g>");
    ws.write(
        "docs/architecture/views/index.svg",
        &format!(
            "<svg viewBox=\"0 0 1 1\" xmlns=\"http://www.w3.org/2000/svg\">{}{}{}{}{}</svg>",
            node("app"),
            node("e2e"),
            node("driver"),
            edge("app", "driver"),
            edge("e2e", "app"),
        ),
    );
    ws.write("docs/architecture/views/index.dot", TWO_EDGE_DOT);
    ws.write(
        &format!("docs/architecture/views/{}", likec4::DRAWN_FILE),
        record,
    );
    ws
}

/// A record saying the view drawn as `dot` draws `app.server ->
/// node_driver` on its first edge and nothing on `e2e -> app`, as a view
/// that filters the second relation out would.
fn record_dropping_e2e_to_app(dot: &str) -> String {
    format!(
        "{{\"index\": [\"{}\", [[[\"app\", \"node_driver\"], [[\"app.server\", \"node_driver\"]]], [[\"e2e\", \"app\"], []]]]}}",
        likec4::fingerprint(dot)
    )
}

/// The edges the `index` page's popover data lists relations for.
fn edges_with_relations(ws: &Workspace) -> Vec<String> {
    let index = std::fs::read_to_string(ws.root().join("out/index.html")).unwrap();
    let open = "<script type=\"application/json\" class=\"viewer-edges\">";
    let data = &index[index.find(open).unwrap_or_else(|| panic!("{index}")) + open.len()..];
    let edges = json(&data.as_bytes()[..data.find("</script>").unwrap()]);
    edges.as_object().unwrap().keys().cloned().collect()
}

#[test]
fn docs_lists_on_each_edge_only_the_relations_its_render_says_it_draws() {
    let ws = two_edge_index(&record_dropping_e2e_to_app(TWO_EDGE_DOT));

    let out = docs_run(&ws, &["-o", "out"]);

    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert_eq!(edges_with_relations(&ws), ["app->node_driver"]);
}

#[test]
fn docs_ignores_what_a_render_recorded_for_a_dot_drawn_since() {
    let ws = two_edge_index(&record_dropping_e2e_to_app(
        "digraph { an earlier drawing }",
    ));

    let out = docs_run(&ws, &["-o", "out"]);

    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert_eq!(edges_with_relations(&ws), ["app->node_driver", "e2e->app"]);
}

#[test]
fn docs_warns_of_a_record_no_render_wrote_and_lists_every_relation() {
    let ws = two_edge_index("{\"edges\": [{\"from\": \"a\", \"to\": \"b\"}]}");

    let out = docs_run(&ws, &["-o", "out"]);

    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let stderr = text(&out.stderr);
    assert!(
        stderr.contains(likec4::DRAWN_FILE) && stderr.contains("asbuilt render"),
        "{stderr}"
    );
    assert_eq!(edges_with_relations(&ws), ["app->node_driver", "e2e->app"]);
}

#[test]
fn docs_without_the_viewer_does_not_read_the_record() {
    let ws = two_edge_index("not a record");

    let out = docs_run(&ws, &["-o", "out", "--no-viewer"]);

    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let stderr = text(&out.stderr);
    assert!(!stderr.contains(likec4::DRAWN_FILE), "{stderr}");
}

#[test]
fn docs_home_and_stylesheet_flags_reach_every_page_resolved_from_its_depth() {
    let ws = scratch_copy();

    let out = docs_run(
        &ws,
        &[
            "-o",
            "out",
            "--home-url",
            "../",
            "--home-title",
            "Site",
            "--stylesheet",
            "../site.css",
        ],
    );

    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let index = std::fs::read_to_string(ws.root().join("out/index.html")).unwrap();
    assert!(
        index.contains("<a class=\"home\" href=\"../\">Site</a>"),
        "{index}"
    );
    assert!(
        index.contains("<link rel=\"stylesheet\" href=\"../site.css\">\n</head>"),
        "{index}"
    );
    let app = std::fs::read_to_string(ws.root().join("out/containers/app.html")).unwrap();
    assert!(
        app.contains("<a class=\"home\" href=\"../../\">Site</a>"),
        "{app}"
    );
    assert!(app.contains("href=\"../../site.css\">\n</head>"), "{app}");
}

#[test]
fn docs_defaults_to_site_under_the_model_directory() {
    let ws = scratch_copy();

    let out = docs_run(&ws, &[]);

    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert!(
        ws.root()
            .join("docs/architecture/site/index.html")
            .is_file()
    );
    assert!(
        ws.root()
            .join("docs/architecture/site/containers/app.html")
            .is_file()
    );
}

#[test]
fn docs_on_a_stale_model_exits_one_and_writes_nothing() {
    let ws = scratch_copy();
    ws.write("app/src/extra.rs", "");
    let lib = ws.root().join("app/src/lib.rs");
    let mut src = std::fs::read_to_string(&lib).unwrap();
    src.push_str("pub mod extra;\n");
    std::fs::write(&lib, src).unwrap();

    let out = docs_run(&ws, &["-o", "out"]);

    assert_eq!(out.status.code(), Some(1), "{}", text(&out.stderr));
    assert!(text(&out.stderr).contains("stale"), "{}", text(&out.stderr));
    assert!(!ws.root().join("out").exists());
}

#[test]
fn docs_without_a_committed_model_exits_two_naming_the_path() {
    let ws = scratch_copy();
    std::fs::remove_file(ws.root().join("docs/architecture/model.c4")).unwrap();

    let out = docs_run(&ws, &["-o", "out"]);

    assert_eq!(out.status.code(), Some(2));
    assert!(
        text(&out.stderr).contains("docs/architecture/model.c4"),
        "{}",
        text(&out.stderr)
    );
}

#[test]
fn docs_with_a_failing_npx_exits_two_and_writes_nothing() {
    let ws = scratch_copy();
    let bin = fake_npx();

    let out = asbuilt()
        .args(["docs", ws.root().to_str().unwrap(), "-o", "out"])
        .env("PATH", path_with(bin.root()))
        .output()
        .unwrap();

    assert_eq!(out.status.code(), Some(2), "{}", text(&out.stderr));
    assert!(text(&out.stderr).contains("npx"), "{}", text(&out.stderr));
    assert!(!ws.root().join("out").exists());
}

#[test]
fn docs_title_and_source_url_come_from_flags_over_the_config_over_the_root_name() {
    let ws = scratch_copy();
    let config = ws.root().join("asbuilt.toml");
    let mut toml = std::fs::read_to_string(&config).unwrap();
    toml.push_str("\n[docs]\ntitle = \"From config\"\nsource_url = \"https://cfg/\"\n");
    std::fs::write(&config, toml).unwrap();

    let flagged = docs_run(
        &ws,
        &[
            "-o",
            "flagged",
            "--title",
            "From flag",
            "--source-url",
            "https://flag/",
        ],
    );
    assert_eq!(flagged.status.code(), Some(0), "{}", text(&flagged.stderr));
    let app = std::fs::read_to_string(ws.root().join("flagged/containers/app.html")).unwrap();
    assert!(app.contains("<h1>app</h1>"), "{app}");
    assert!(
        app.contains("href=\"https://flag/app/src/server.rs\""),
        "{app}"
    );
    assert!(app.contains("<title>From flag · app</title>"), "{app}");

    let configured = docs_run(&ws, &["-o", "configured"]);
    assert_eq!(configured.status.code(), Some(0));
    let index = std::fs::read_to_string(ws.root().join("configured/index.html")).unwrap();
    assert!(index.contains("<h1>From config</h1>"), "{index}");
    let app = std::fs::read_to_string(ws.root().join("configured/containers/app.html")).unwrap();
    assert!(
        app.contains("href=\"https://cfg/app/src/server.rs\""),
        "{app}"
    );

    std::fs::write(
        &config,
        std::fs::read_to_string(&config)
            .unwrap()
            .split("[docs]")
            .next()
            .unwrap(),
    )
    .unwrap();
    let bare = docs_run(&ws, &["-o", "bare"]);
    assert_eq!(bare.status.code(), Some(0));
    let index = std::fs::read_to_string(ws.root().join("bare/index.html")).unwrap();
    let root_name = ws
        .root()
        .canonicalize()
        .unwrap()
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    assert!(index.contains(&format!("<h1>{root_name}</h1>")), "{index}");
    let app = std::fs::read_to_string(ws.root().join("bare/containers/app.html")).unwrap();
    assert!(!app.contains("app/src/server.rs\""), "{app}");
}

/// The consumer fixture, model and all, as the first commit on `main`.
fn fixture_repo() -> GitRepo {
    let repo = GitRepo::new();
    repo.workspace().copy_from(&fixture());
    repo.commit_all("the fixture");
    repo
}

/// Survey `root` in the repository's working tree and commit the result.
fn survey_and_commit(repo: &GitRepo, root: &Path, message: &str) -> String {
    let out = run(&["survey", root.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    repo.commit_all(message)
}

fn diff(root: &Path, range: &str) -> Output {
    diff_with(root, range, &[])
}

fn diff_with(root: &Path, range: &str, extra: &[&str]) -> Output {
    isolated_from_git(&mut asbuilt())
        .args(["diff", range, root.to_str().unwrap()])
        .args(extra)
        .output()
        .unwrap()
}

/// The lines under the heading, one per change.
fn change_lines(stdout: &[u8]) -> Vec<String> {
    text(stdout)
        .lines()
        .skip(1)
        .map(|line| line.trim().to_string())
        .collect()
}

/// Add `app.store` to the fixture at `under` (`""` for the root).
fn add_a_store_module(ws: &Workspace, under: &str) {
    ws.write(
        &format!("{under}app/src/lib.rs"),
        "//! The app.\n\npub mod client;\npub mod server;\npub mod store;\n",
    );
    ws.write(&format!("{under}app/src/store.rs"), "//! Keeps state.\n");
}

fn drop_the_e2e_call(ws: &Workspace) {
    ws.write("e2e/tests/it.rs", "#[test]\nfn t() {}\n");
}

/// Add a module, drop a relation, and give another relation an item.
fn change_the_architecture(ws: &Workspace) {
    add_a_store_module(ws, "");
    drop_the_e2e_call(ws);
    ws.append("app/src/server.rs", "\npub const PORT: u16 = 0;\n");
    ws.append(
        "app/src/client.rs",
        "\npub fn port() -> u16 {\n    crate::server::PORT\n}\n",
    );
}

/// The fixture on `main`, then a branch `feature` that adds `app.store`
/// while `main` drops the e2e call; with the SHAs of the branch point and
/// of `feature`.
fn diverged_repo() -> (GitRepo, [String; 2]) {
    let repo = fixture_repo();
    let base = repo.git(&["rev-parse", "HEAD"]);
    repo.git(&["checkout", "--quiet", "-b", "feature"]);
    add_a_store_module(repo.workspace(), "");
    let feature = survey_and_commit(&repo, repo.root(), "add a module on the branch");
    repo.git(&["checkout", "--quiet", "main"]);
    drop_the_e2e_call(repo.workspace());
    survey_and_commit(&repo, repo.root(), "drop a relation on main");
    (repo, [base, feature])
}

#[test]
fn diff_names_what_changed_between_two_revisions() {
    let repo = fixture_repo();
    change_the_architecture(repo.workspace());
    survey_and_commit(&repo, repo.root(), "change the architecture");

    let out = diff(repo.root(), "HEAD~1..HEAD");

    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert_eq!(
        change_lines(&out.stdout),
        [
            "+ module app.store",
            "~ app.client -> app.server: + PORT",
            "- e2e.tests -[calls]-> app.client",
        ]
    );
}

#[test]
fn diff_between_revisions_with_one_architecture_reports_no_change() {
    let repo = fixture_repo();
    let from = repo.git(&["rev-parse", "HEAD"]);
    repo.workspace()
        .append("app/src/server.rs", "\n// Nothing the model records.\n");
    let to = repo.commit_all("touch a source file");

    let out = diff(repo.root(), "HEAD~1..HEAD");

    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let report = text(&out.stdout);
    let lines: Vec<&str> = report.lines().collect();
    assert!(
        lines.len() == 1
            && lines[0].starts_with("docs/architecture/model.c4: ")
            && lines[0].ends_with(&format!(" HEAD~1..HEAD ({}..{})", &from[..7], &to[..7])),
        "{report}"
    );
}

#[test]
fn diff_with_three_dots_compares_from_the_merge_base() {
    let (repo, _) = diverged_repo();

    let out = diff(repo.root(), "main...feature");

    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert_eq!(change_lines(&out.stdout), ["+ module app.store"]);
}

#[test]
fn diff_with_three_dots_names_the_merge_base_it_compared_from() {
    let (repo, [base, feature]) = diverged_repo();

    let out = diff(repo.root(), "main...feature");

    let report = text(&out.stdout);
    let heading = report.lines().next().unwrap_or_default();
    assert!(
        heading.ends_with(&format!(
            " main...feature ({}..{})",
            &base[..7],
            &feature[..7]
        )),
        "{report}"
    );
}

#[test]
fn diff_with_three_dots_fails_when_the_revisions_share_no_history() {
    let repo = fixture_repo();
    repo.git(&["checkout", "--quiet", "--orphan", "elsewhere"]);
    repo.commit_all("a second root");

    let out = diff(repo.root(), "main...elsewhere");

    assert_eq!(out.status.code(), Some(2), "{}", text(&out.stdout));
    let err = text(&out.stderr);
    assert!(
        err.contains("`main`") && err.contains("`elsewhere`"),
        "{err}"
    );
}

#[test]
fn diff_reads_the_model_at_the_configured_path() {
    let repo = GitRepo::new();
    let ws = repo.workspace();
    ws.copy_from(&fixture());
    std::fs::remove_dir_all(ws.root().join("docs")).unwrap();
    ws.append("asbuilt.toml", "\n[output]\npath = \"arch/model.c4\"\n");
    survey_and_commit(&repo, repo.root(), "the fixture, with its model elsewhere");
    add_a_store_module(ws, "");
    survey_and_commit(&repo, repo.root(), "add a module");

    let out = diff(repo.root(), "HEAD~1..HEAD");

    let report = text(&out.stdout);
    assert!(report.starts_with("arch/model.c4: 1 change "), "{report}");
}

#[test]
fn diff_refuses_a_model_outside_the_root_before_reading_git() {
    let repo = fixture_repo();
    repo.workspace()
        .append("asbuilt.toml", "\n[output]\npath = \"../model.c4\"\n");

    let out = diff(repo.root(), "nope..HEAD");

    assert_eq!(out.status.code(), Some(2), "{}", text(&out.stdout));
    let err = text(&out.stderr);
    assert!(err.contains("model.c4") && !err.contains("`nope`"), "{err}");
}

#[test]
fn diff_reads_a_model_missing_at_one_revision_as_empty() {
    let repo = fixture_repo();
    repo.git(&["rm", "--quiet", "-r", "docs"]);
    repo.commit_all("before asbuilt");
    survey_and_commit(&repo, repo.root(), "adopt asbuilt");

    let out = diff(repo.root(), "HEAD~1..HEAD");

    let lines = change_lines(&out.stdout);
    let not_added: Vec<&String> = lines.iter().filter(|l| !l.starts_with("+ ")).collect();
    assert!(not_added.is_empty(), "{lines:#?}");
    // The fixture's six elements and three relations.
    assert_eq!(lines.len(), 9, "{lines:#?}");
}

#[test]
fn diff_reads_the_model_of_a_root_below_the_top_of_the_repository() {
    let repo = GitRepo::new();
    repo.workspace().copy_into(&fixture(), "sub");
    repo.commit_all("the fixture, one level down");
    add_a_store_module(repo.workspace(), "sub/");
    let root = repo.root().join("sub");
    survey_and_commit(&repo, &root, "add a module");

    let out = diff(&root, "HEAD~1..HEAD");

    assert_eq!(
        change_lines(&out.stdout),
        ["+ module app.store"],
        "{}",
        text(&out.stderr)
    );
}

#[test]
fn diff_fails_when_the_model_is_missing_at_both() {
    let repo = fixture_repo();
    repo.git(&["rm", "--quiet", "-r", "docs"]);
    repo.commit_all("no model");
    repo.git(&["tag", "first"]);
    repo.commit_all("still no model");

    let out = diff(repo.root(), "first..main");

    assert_eq!(out.status.code(), Some(2), "{}", text(&out.stdout));
    let err = text(&out.stderr);
    assert!(
        err.contains("docs/architecture/model.c4") && err.contains("first") && err.contains("main"),
        "{err}"
    );
}

#[test]
fn diff_fails_on_a_revision_git_cannot_resolve() {
    let repo = fixture_repo();

    let out = diff(repo.root(), "nope..HEAD");

    assert_eq!(out.status.code(), Some(2), "{}", text(&out.stdout));
    assert!(
        text(&out.stderr).contains("`nope`"),
        "{}",
        text(&out.stderr)
    );
}

#[test]
fn diff_fails_on_an_argument_that_is_not_a_range() {
    let repo = fixture_repo();

    let out = diff(repo.root(), "HEAD");

    assert_eq!(out.status.code(), Some(2), "{}", text(&out.stdout));
    assert!(
        text(&out.stderr).contains("`HEAD`"),
        "{}",
        text(&out.stderr)
    );
}

#[test]
fn diff_of_a_model_this_release_did_not_write_prints_the_patch() {
    let repo = hand_edited_repo();

    let out = diff(repo.root(), "HEAD~1..HEAD");

    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert_eq!(
        text(&out.stdout).lines().next(),
        Some("--- a/docs/architecture/model.c4")
    );
}

fn diff_json(root: &Path, range: &str) -> Output {
    diff_with(root, range, &["--format", "json"])
}

#[test]
fn diff_of_a_model_this_release_did_not_write_says_so_on_stderr() {
    let repo = hand_edited_repo();

    let out = diff(repo.root(), "HEAD~1..HEAD");

    assert_eq!(
        text(&out.stderr).lines().collect::<Vec<_>>(),
        [
            "docs/architecture/model.c4: not a model this release wrote in HEAD~1..HEAD; see the diff"
        ]
    );
}

#[test]
fn diff_json_names_changes_as_check_json_does() {
    let repo = fixture_repo();
    change_the_architecture(repo.workspace());
    let check = run(&["check", repo.root().to_str().unwrap(), "--format", "json"]);
    survey_and_commit(&repo, repo.root(), "change the architecture");

    let out = diff_json(repo.root(), "HEAD~1..HEAD");

    let checked = json(&check.stdout)["changes"].clone();
    // An element, a relation, and a changed relation, so the two cannot
    // agree by both being empty.
    assert_eq!(checked.as_array().map(Vec::len), Some(3), "{checked:#}");
    assert_eq!(
        (out.status.code(), json(&out.stdout)["changes"].clone()),
        (Some(0), checked)
    );
}

#[test]
fn diff_json_between_revisions_with_one_architecture_is_unchanged() {
    let repo = fixture_repo();
    let from = repo.git(&["rev-parse", "HEAD"]);
    repo.workspace()
        .append("app/src/server.rs", "\n// Nothing the model records.\n");
    let to = repo.commit_all("touch a source file");

    let out = diff_json(repo.root(), "HEAD~1..HEAD");

    assert_eq!(
        json(&out.stdout),
        serde_json::json!({
            "model": "docs/architecture/model.c4",
            "from": {"rev": "HEAD~1", "commit": from},
            "to": {"rev": "HEAD", "commit": to},
            "changed": false,
            "readable": true,
            "changes": [],
            "diff": null,
        })
    );
}

#[test]
fn diff_json_with_three_dots_names_the_merge_base_as_the_earlier_commit() {
    let (repo, [base, feature]) = diverged_repo();

    let out = diff_json(repo.root(), "main...feature");

    let report = json(&out.stdout);
    assert_eq!(
        (&report["from"], &report["to"]),
        (
            &serde_json::json!({"rev": "main", "commit": base}),
            &serde_json::json!({"rev": "feature", "commit": feature})
        )
    );
}

/// The fixture's model hand-edited in a second commit, so asbuilt cannot
/// read it back at `HEAD`.
fn hand_edited_repo() -> GitRepo {
    let repo = fixture_repo();
    let model = repo.root().join("docs/architecture/model.c4");
    let written = std::fs::read_to_string(&model).unwrap();
    std::fs::write(
        &model,
        written.replacen("// GENERATED by asbuilt.", "// mine.", 1),
    )
    .unwrap();
    repo.commit_all("hand-edit the model");
    repo
}

#[test]
fn diff_json_reports_an_unreadable_model_with_the_diff() {
    let repo = hand_edited_repo();

    let out = diff_json(repo.root(), "HEAD~1..HEAD");

    let report = json(&out.stdout);
    let first_line = report["diff"]
        .as_str()
        .and_then(|patch| patch.lines().next());
    assert_eq!(
        (
            out.status.code(),
            &report["readable"],
            &report["changes"],
            first_line
        ),
        (
            Some(0),
            &serde_json::json!(false),
            &serde_json::Value::Null,
            Some("--- a/docs/architecture/model.c4")
        ),
        "{report:#}"
    );
}

#[test]
fn diff_json_of_an_unreadable_model_writes_nothing_to_stderr() {
    let repo = hand_edited_repo();

    let out = diff_json(repo.root(), "HEAD~1..HEAD");

    assert_eq!(text(&out.stderr), "");
}

fn diff_markdown(root: &Path, range: &str) -> Output {
    diff_with(root, range, &["--format", "markdown"])
}

/// The lines inside the comment's fenced blocks, one per change.
fn listed(comment: &str) -> Vec<&str> {
    let mut inside = false;
    let mut lines = Vec::new();
    for line in comment.lines() {
        if line.starts_with("```") {
            inside = !inside;
        } else if inside {
            lines.push(line);
        }
    }
    lines
}

#[test]
fn diff_markdown_is_the_pull_request_comment() {
    let repo = fixture_repo();
    let from = repo.git(&["rev-parse", "HEAD"]);
    change_the_architecture(repo.workspace());
    let to = survey_and_commit(&repo, repo.root(), "change the architecture");

    let out = diff_markdown(repo.root(), "HEAD~1..HEAD");

    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let comment = text(&out.stdout);
    let heading = format!(
        "**`docs/architecture/model.c4`: 3 changes in `{}..{}`**",
        &from[..7],
        &to[..7]
    );
    // The action finds its comment by the first line, so it is spelled out.
    assert_eq!(
        (
            comment.lines().take(2).collect::<Vec<_>>(),
            listed(&comment)
        ),
        (
            vec!["<!-- asbuilt-diff -->", heading.as_str()],
            vec![
                "+ module app.store",
                "- e2e.tests -[calls]-> app.client",
                "~ app.client -> app.server: + PORT",
            ]
        ),
        "{comment}"
    );
}

/// The code spans of the comment's last line, in order.
fn last_spans(comment: &str) -> Vec<&str> {
    let last = comment.lines().last().unwrap_or_default();
    last.split('`').skip(1).step_by(2).collect()
}

#[test]
fn diff_markdown_ends_with_the_command_that_draws_it() {
    let (repo, [base, _]) = diverged_repo();

    let out = diff_markdown(repo.root(), "main...feature");

    let comment = text(&out.stdout);
    let command = format!("asbuilt docs --diff-from {base} -o asbuilt-diff");
    assert!(
        last_spans(&comment).contains(&command.as_str()),
        "{command}\n{comment}"
    );
}

#[test]
fn diff_markdown_s_command_names_a_root_below_the_repository_s_top() {
    let repo = GitRepo::new();
    repo.workspace().copy_into(&fixture(), "sub");
    let from = repo.commit_all("the fixture below the top");
    add_a_store_module(repo.workspace(), "sub/");
    survey_and_commit(&repo, &repo.root().join("sub"), "add a module");

    let out = diff_markdown(&repo.root().join("sub"), "HEAD~1..HEAD");

    let comment = text(&out.stdout);
    let command = format!("asbuilt docs sub --diff-from {from} -o asbuilt-diff");
    assert!(
        last_spans(&comment).contains(&command.as_str()),
        "{command}\n{comment}"
    );
}

#[test]
fn diff_markdown_gives_no_command_when_the_later_commit_has_no_model() {
    let repo = fixture_repo();
    std::fs::remove_file(repo.root().join("docs/architecture/model.c4")).unwrap();
    repo.commit_all("drop the model");

    let out = diff_markdown(repo.root(), "HEAD~1..HEAD");

    let comment = text(&out.stdout);
    assert_eq!(
        (out.status.code(), comment.contains("--diff-from")),
        (Some(0), false),
        "{comment}"
    );
}

#[test]
fn diff_markdown_of_an_unreadable_model_writes_nothing_to_stderr() {
    let repo = hand_edited_repo();

    let out = diff_markdown(repo.root(), "HEAD~1..HEAD");

    assert_eq!(
        (out.status.code(), text(&out.stderr)),
        (Some(0), String::new())
    );
}

/// Whether `command --format markdown` stops as a bad argument: exit 2
/// with the value named, which no other error of these commands does.
fn refuses_markdown(command: &str) -> (Option<i32>, bool) {
    let out = run(&[command, fixture().to_str().unwrap(), "--format", "markdown"]);
    (out.status.code(), text(&out.stderr).contains("'markdown'"))
}

#[test]
fn conform_does_not_take_the_markdown_format() {
    assert_eq!(refuses_markdown("conform"), (Some(2), true));
}

#[test]
fn check_does_not_take_the_markdown_format() {
    assert_eq!(refuses_markdown("check"), (Some(2), true));
}
