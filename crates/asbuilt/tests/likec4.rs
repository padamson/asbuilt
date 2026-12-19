// Tests that run the real LikeC4 parser over what the emitter produces.
// They need `npx` (Node) and, the first time, the network to fetch the
// pinned likec4; a fresh clone may lack both, so they are gated, not
// skipped. The `LikeC4 validate` CI job runs them on ubuntu.

mod common;

use std::collections::BTreeMap;
use std::path::Path;

use asbuilt::likec4::{self, Package};
use asbuilt_core::model::{Element, ElementKind, Id, Model, Relation, RelationKind};
use asbuilt_core::{Config, EmitOptions, emit};
use common::{GitRepo, Workspace, isolated_from_git};

fn id(s: &str) -> Id {
    s.split('.').map(str::to_string).collect()
}

fn element(s: &str, kind: ElementKind) -> Element {
    Element {
        id: id(s),
        kind,
        title: s.rsplit('.').next().unwrap().to_string(),
        description: None,
        technology: None,
        path: None,
        tags: vec![],
    }
}

fn relation(source: &str, target: &str, kind: RelationKind, items: &[&str]) -> Relation {
    Relation {
        source: id(source),
        target: id(target),
        kind,
        items: items.iter().map(|s| s.to_string()).collect(),
        technology: None,
    }
}

/// Every shape the emitter can produce (every surveyed kind among them:
/// a bin beside the lib, the tests and the examples elements), plus the
/// ids most likely to collide with LikeC4 keywords: a module named
/// `model`, one named `view`, one named `element`, and a crate named
/// `views`, and each word a likec4 bump added to the grammar, reserved
/// (`sizing`, `descriptionFile`) or accepted as an id (`diff`, `add`,
/// `remove`).
fn probe_model() -> Model {
    let mut app = element("app", ElementKind::Container);
    app.technology = Some("library crate".into());
    app.path = Some("crates/app".into());
    app.description = Some("An app. It's the one with a quote.\n\n- a list\n- of two".into());
    let mut model_mod = element("app.model", ElementKind::Component);
    model_mod.path = Some("crates/app/src/model.rs".into());
    let mut view_mod = element("app.view", ElementKind::Component);
    view_mod.path = Some("crates/app/src/view.rs".into());
    // Reserved from likec4 1.60.0, so emitted as `sizing_`.
    let mut sizing_mod = element("app.sizing", ElementKind::Component);
    sizing_mod.path = Some("crates/app/src/sizing.rs".into());
    // Reserved from likec4 1.61.0, so emitted as `descriptionFile_`.
    let mut description_file_mod = element("app.descriptionFile", ElementKind::Component);
    description_file_mod.path = Some("crates/app/src/descriptionFile.rs".into());
    // Keywords from likec4 1.61.0 its `Id` rule accepts, so they keep their names.
    let mut diff_mod = element("app.diff", ElementKind::Component);
    diff_mod.path = Some("crates/app/src/diff.rs".into());
    let mut add_mod = element("app.add", ElementKind::Component);
    add_mod.path = Some("crates/app/src/add.rs".into());
    let mut remove_mod = element("app.remove", ElementKind::Component);
    remove_mod.path = Some("crates/app/src/remove.rs".into());
    let mut inner = element("app.view.element", ElementKind::Component);
    inner.path = Some("crates/app/src/view/element.rs".into());
    let mut cli = element("app.cli", ElementKind::Bin);
    cli.tags = vec!["bin".into()];
    cli.path = Some("crates/app/src/bin/cli.rs".into());
    let mut tests = element("app.tests", ElementKind::Tests);
    tests.tags = vec!["tests".into()];
    tests.path = Some("crates/app/tests".into());
    let mut examples = element("app.examples", ElementKind::Examples);
    examples.tags = vec!["examples".into()];
    examples.path = Some("crates/app/examples".into());
    let mut views = element("views", ElementKind::Container);
    views.technology = Some("binary".into());
    let mut digit = element("3d-lib", ElementKind::Container);
    digit.technology = Some("library crate".into());
    let mut driver = element("node_driver", ElementKind::External("process".into()));
    driver.tags = vec!["external".into()];
    driver.technology = Some("Node.js process".into());
    let mut browsers = element("browsers", ElementKind::External("browser".into()));
    browsers.tags = vec!["external".into()];

    let mut spawns = relation("app.model", "node_driver", RelationKind::Uses, &["spawns"]);
    spawns.technology = Some("stdio".into());
    Model {
        elements: vec![
            app,
            model_mod,
            view_mod,
            sizing_mod,
            description_file_mod,
            diff_mod,
            add_mod,
            remove_mod,
            inner,
            cli,
            tests,
            examples,
            views,
            digit,
            driver,
            browsers,
        ],
        relations: vec![
            relation(
                "app.model",
                "app.view",
                RelationKind::Implements,
                &["Render"],
            ),
            relation(
                "app.view",
                "app.model",
                RelationKind::Constructs,
                &["Model", "Thing"],
            ),
            relation(
                "app.tests",
                "app.view.element",
                RelationKind::Calls,
                &["render"],
            ),
            relation("views", "app.model", RelationKind::NamesType, &["Model"]),
            relation("3d-lib", "app", RelationKind::Uses, &[]),
            spawns,
            relation("node_driver", "browsers", RelationKind::Uses, &["drives"]),
        ],
        ..Default::default()
    }
}

#[test]
#[ignore = "needs npx (Node) and network; run with: cargo nextest run --workspace --run-ignored only -E 'test(/^likec4_/)'"]
fn likec4_validate_accepts_an_emitted_model() {
    let text = emit(
        &probe_model(),
        &EmitOptions::for_output_path("docs/architecture/model.c4"),
    );
    let ws = Workspace::new();
    let path = ws.write("docs/architecture/model.c4", &text);

    let result = likec4::validate(&Package::pinned(), path.parent().unwrap());

    assert!(
        result.is_ok(),
        "{}\n--- emitted ---\n{text}",
        result.unwrap_err()
    );
}

#[test]
#[ignore = "needs npx (Node) and network; run with: cargo nextest run --workspace --run-ignored only -E 'test(/^likec4_/)'"]
fn likec4_validate_rejects_a_relation_to_an_unknown_element() {
    let ws = Workspace::new();
    let path = ws.write(
        "model.c4",
        "specification {\n  element container\n}\nmodel {\n  a = container 'a'\n  a -> nope\n}\n",
    );

    let result = likec4::validate(&Package::pinned(), path.parent().unwrap());

    match result {
        Err(likec4::LikeC4Error::Failed { output, .. }) => {
            assert!(
                output.contains("nope"),
                "output should name the bad id:\n{output}"
            );
        }
        other => panic!("expected Failed, got {other:?}"),
    }
}

/// Every fixture snapshot, one directory at a time (likec4 merges every
/// `.c4` under a path into one model). The count is asserted so an
/// empty glob cannot pass.
#[test]
#[ignore = "needs npx (Node) and network; run with: cargo nextest run --workspace --run-ignored only -E 'test(/^likec4_/)'"]
fn likec4_validate_accepts_every_fixture_snapshot() {
    let fixtures =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../asbuilt-rust/tests/fixtures");
    let ws = Workspace::new();
    let mut validated = 0;
    let mut cases: Vec<_> = std::fs::read_dir(&fixtures)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    cases.sort();
    for case in &cases {
        let snapshot = case.join("expected.c4");
        if !snapshot.is_file() {
            continue;
        }
        let name = case.file_name().unwrap().to_str().unwrap();
        let text = std::fs::read_to_string(&snapshot).unwrap();
        let path = ws.write(&format!("{name}/model.c4"), &text);
        let result = likec4::validate(&Package::pinned(), path.parent().unwrap());
        assert!(result.is_ok(), "{name}: {}", result.unwrap_err());
        validated += 1;
    }
    assert_eq!(
        validated,
        cases.len(),
        "every fixture directory must carry an expected.c4"
    );
    assert!(validated > 0);
}

#[test]
#[ignore = "needs npx (Node) and network; run with: cargo nextest run --workspace --run-ignored only -E 'test(/^likec4_/)'"]
fn likec4_validate_accepts_the_consumer_fixture_model() {
    let committed = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/consumer/docs/architecture/model.c4");
    let text = std::fs::read_to_string(&committed).unwrap();
    let ws = Workspace::new();
    let path = ws.write("model.c4", &text);

    let result = likec4::validate(&Package::pinned(), path.parent().unwrap());

    assert!(result.is_ok(), "{}", result.unwrap_err());
}

fn consumer_copy() -> Workspace {
    let ws = Workspace::new();
    ws.copy_from(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/consumer"));
    ws
}

/// A description too long for any box to show whole.
const LONG: &str = "Talks to the driver over its standard input and output, one request \
    per line, and waits for each answer before it sends the next, so that a driver which \
    stops answering holds up the server rather than piling requests into a pipe nobody \
    reads, and the server can name the request it was waiting on when it gives up.";

/// The consumer fixture, surveyed with [`LONG`] as `app.server`'s
/// description.
fn consumer_with_a_long_description() -> Workspace {
    let ws = consumer_copy();
    let code = std::fs::read_to_string(ws.root().join("app/src/server.rs")).unwrap();
    ws.write(
        "app/src/server.rs",
        &code.replacen("Talks to the driver.", LONG, 1),
    );
    asbuilt_ok(&ws, &["survey"]);
    ws
}

/// Run `asbuilt <args> <root>` on the workspace, and fail with its stderr
/// unless it exits 0.
fn asbuilt_ok(ws: &Workspace, args: &[&str]) {
    let out = isolated_from_git(&mut std::process::Command::new(env!(
        "CARGO_BIN_EXE_asbuilt"
    )))
    .args(args)
    .arg(ws.root())
    .output()
    .unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
#[ignore = "needs npx (Node) and network; run with: cargo nextest run --workspace --run-ignored only -E 'test(/^likec4_/)'"]
fn likec4_export_json_is_free_of_relative_links_and_keeps_the_elements() {
    let ws = consumer_copy();
    let dir = ws.root().join("docs/architecture");
    let out = dir.join("model.json");

    likec4::export_json(&Package::pinned(), &dir, &out).unwrap();

    let text = std::fs::read_to_string(&out).unwrap();
    assert!(
        !text.contains("\"relative\""),
        "relative links survived:\n{text}"
    );
    assert!(
        !text.contains("file://"),
        "an absolute file URL survived:\n{text}"
    );
    let value: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert!(value["elements"]["app.server"].is_object(), "{text}");
    assert!(value["elements"]["node_driver"].is_object(), "{text}");
    assert!(
        text.ends_with("}\n"),
        "pretty-printed with a trailing newline"
    );
}

/// A crate whose modules are joined by one relation of each kind, so every
/// edge in its view carries a single kind.
fn one_relation_of_each_kind() -> Model {
    let mut elements = vec![element("app", ElementKind::Container)];
    for name in ["a", "b", "c", "d", "e", "f"] {
        elements.push(element(&format!("app.{name}"), ElementKind::Component));
    }
    Model {
        elements,
        relations: vec![
            relation("app.a", "app.b", RelationKind::Implements, &["T"]),
            relation("app.a", "app.c", RelationKind::Constructs, &["C"]),
            relation("app.a", "app.d", RelationKind::Calls, &["f"]),
            relation("app.a", "app.e", RelationKind::NamesType, &["N"]),
            relation("app.a", "app.f", RelationKind::Uses, &["u"]),
        ],
        ..Default::default()
    }
}

/// One attribute's value in a dot statement, unquoted.
fn dot_attribute(statement: &str, key: &str) -> Option<String> {
    let rest = statement.split(&format!("{key}=")).nth(1)?;
    let value: String = rest
        .chars()
        .take_while(|c| !matches!(c, ',' | '\n' | ']'))
        .collect();
    Some(value.trim().trim_matches('"').to_string())
}

/// Every edge of a LikeC4 dot file, by its target's model id: the
/// arrowhead and the line style Graphviz draws it with.
fn edges_by_target(dot: &str) -> BTreeMap<String, (String, String)> {
    let statements: Vec<&str> = dot.split("];").collect();
    let ids: BTreeMap<&str, String> = statements
        .iter()
        .filter(|s| !s.contains(" -> "))
        .filter_map(|s| {
            let name = s.split(" [").next()?.split_whitespace().last()?;
            Some((name, dot_attribute(s, "likec4_id")?))
        })
        .collect();
    statements
        .iter()
        .filter_map(|s| {
            let target = s.split(" -> ").nth(1)?.split(" [").next()?.trim();
            Some((
                ids.get(target)?.clone(),
                (dot_attribute(s, "arrowhead")?, dot_attribute(s, "style")?),
            ))
        })
        .collect()
}

/// `model` emitted and rendered by `package`; the dot file of `view`.
fn rendered(package: &Package, model: &Model, view: &str) -> String {
    let ws = Workspace::new();
    let text = emit(
        model,
        &EmitOptions::for_output_path("docs/architecture/model.c4"),
    );
    ws.write("docs/architecture/model.c4", &text);
    let dir = ws.root().join("docs/architecture");
    likec4::render(package, &dir, &dir.join("views")).unwrap();
    std::fs::read_to_string(dir.join(format!("views/{view}.dot"))).unwrap()
}

#[test]
#[ignore = "needs npx (Node) and network; run with: cargo nextest run --workspace --run-ignored only -E 'test(/^likec4_/)'"]
fn likec4_render_draws_each_relation_kind_with_its_head_and_line() {
    let pair = |head: &str, line: &str| (head.to_string(), line.to_string());
    assert_eq!(
        edges_by_target(&rendered(
            &Package::pinned(),
            &one_relation_of_each_kind(),
            "view_app"
        )),
        BTreeMap::from([
            ("app.b".to_string(), pair("onormal", "solid")),
            ("app.c".to_string(), pair("diamond", "solid")),
            ("app.d".to_string(), pair("vee", "solid")),
            ("app.e".to_string(), pair("dot", "dotted")),
            ("app.f".to_string(), pair("odot", "dotted")),
        ])
    );
}

/// Two crates and two module relations between them, of `first` and
/// `second`: the index draws one crate-to-crate edge for both.
fn merged(first: RelationKind, second: RelationKind) -> Model {
    Model {
        elements: vec![
            element("x", ElementKind::Container),
            element("x.m", ElementKind::Component),
            element("x.n", ElementKind::Component),
            element("y", ElementKind::Container),
            element("y.p", ElementKind::Component),
        ],
        relations: vec![
            relation("x.m", "y.p", first, &["a"]),
            relation("x.n", "y.p", second, &["b"]),
        ],
        ..Default::default()
    }
}

/// The merged edge into `y` on the index: its head and line.
fn merged_edge(first: RelationKind, second: RelationKind) -> Option<(String, String)> {
    edges_by_target(&rendered(
        &Package::pinned(),
        &merged(first, second),
        "index",
    ))
    .remove("y")
}

#[test]
#[ignore = "needs npx (Node) and network; run with: cargo nextest run --workspace --run-ignored only -E 'test(/^likec4_/)'"]
fn likec4_render_draws_an_edge_merging_kinds_of_one_line_with_a_filled_triangle_on_it() {
    assert_eq!(
        merged_edge(RelationKind::Implements, RelationKind::Calls),
        Some(("normal".to_string(), "solid".to_string()))
    );
}

#[test]
#[ignore = "needs npx (Node) and network; run with: cargo nextest run --workspace --run-ignored only -E 'test(/^likec4_/)'"]
fn likec4_render_draws_an_edge_merging_kinds_of_two_lines_with_a_filled_triangle_dashed() {
    assert_eq!(
        merged_edge(RelationKind::Implements, RelationKind::Uses),
        Some(("normal".to_string(), "dashed".to_string()))
    );
}

#[test]
#[ignore = "needs npx (Node) and network; run with: cargo nextest run --workspace --run-ignored only -E 'test(/^likec4_/)'"]
fn likec4_render_writes_one_svg_per_view_and_replaces_only_its_own_files() {
    let ws = consumer_copy();
    let dir = ws.root().join("docs/architecture");
    let out = dir.join("views");
    // A view an earlier render made that the model no longer has, and a
    // file no render made.
    ws.write("docs/architecture/views/gone.svg", "<svg/>");
    ws.write(
        "docs/architecture/views/gone.dot",
        "digraph { graph [likec4_viewId=gone]; }",
    );
    ws.write("docs/architecture/views/logo.svg", "<svg id=\"logo\"/>");

    let svgs = likec4::render(&Package::pinned(), &dir, &out).unwrap();

    assert!(
        !out.join("gone.svg").exists(),
        "a stale SVG survived render"
    );
    assert!(
        !out.join("gone.dot").exists(),
        "a stale dot survived render"
    );
    assert!(out.join("logo.svg").is_file(), "render removed a stranger");
    assert!(!out.join(likec4::RENDER_SCRATCH).exists());

    let names: Vec<String> = svgs
        .iter()
        .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, ["index.svg", "view_app.svg", "view_e2e.svg"]);
    for svg in &svgs {
        let text = std::fs::read_to_string(svg).unwrap();
        assert!(text.contains("<svg"), "{} is not an SVG", svg.display());
    }
}

#[test]
#[ignore = "needs npx (Node) and network; run with: cargo nextest run --workspace --run-ignored only -E 'test(/^likec4_/)'"]
fn likec4_render_records_only_the_relations_a_filtered_view_draws() {
    let ws = consumer_copy();
    let dir = ws.root().join("docs/architecture");
    let out = dir.join("views");
    // The model's two relations between top-level elements are
    // e2e.tests -> app.client (calls) and app.server -> node_driver (uses).
    ws.write(
        "docs/architecture/views.c4",
        "views {\n  view no_uses {\n    include *\n    exclude * -> * where kind is uses\n  }\n}\n",
    );

    likec4::render(&Package::pinned(), &dir, &out).unwrap();

    let dot = std::fs::read_to_string(out.join("no_uses.dot")).unwrap();
    let recorded = likec4::read_drawn(&out).unwrap().remove("no_uses");
    assert_eq!(
        recorded.and_then(|drawn| drawn.for_dot(&dot)),
        Some(BTreeMap::from([(
            ("e2e".to_string(), "app".to_string()),
            [("e2e.tests".to_string(), "app.client".to_string())].into()
        )]))
    );
}

#[test]
#[ignore = "needs npx (Node) and network; run with: cargo nextest run --workspace --run-ignored only -E 'test(/^likec4_/)'"]
fn likec4_a_themed_kind_validates_and_renders_in_its_color() {
    let ws = consumer_copy();
    let config = ws.root().join("asbuilt.toml");
    let mut toml = std::fs::read_to_string(&config).unwrap();
    toml.push_str("\n[theme]\ncontainer = \"#f0a884\"\n");
    std::fs::write(&config, toml).unwrap();
    for command in ["survey", "validate", "render"] {
        asbuilt_ok(&ws, &[command]);
    }
    let dot = std::fs::read_to_string(ws.root().join("docs/architecture/views/index.dot")).unwrap();
    assert!(dot.contains("fillcolor=\"#f0a884\""), "{dot}");
}

#[test]
#[ignore = "needs npx (Node) and network; run with: cargo nextest run --workspace --run-ignored only -E 'test(/^likec4_/)'"]
fn likec4_the_cli_validate_export_and_render_subcommands_exit_zero() {
    let ws = consumer_copy();
    for args in [
        &["validate"][..],
        &["export", "json"],
        &["render", "-o", "out/views"],
    ] {
        asbuilt_ok(&ws, args);
    }
    assert!(ws.root().join("docs/architecture/model.json").is_file());
    assert!(ws.root().join("out/views/index.svg").is_file());
}

#[test]
#[ignore = "needs npx (Node) and network; run with: cargo nextest run --workspace --run-ignored only -E 'test(/^likec4_/)'"]
fn likec4_the_cli_validate_exits_one_on_a_broken_curated_view() {
    let ws = consumer_copy();
    ws.write(
        "docs/architecture/views.c4",
        "views {\n  view broken {\n    include app.nope\n  }\n}\n",
    );

    let out = std::process::Command::new(env!("CARGO_BIN_EXE_asbuilt"))
        .args(["validate", ws.root().to_str().unwrap()])
        .output()
        .unwrap();

    assert_eq!(out.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("nope") && stderr.contains("rejected"),
        "{stderr}"
    );
}

#[test]
#[ignore = "needs npx (Node) and network; run with: cargo nextest run --workspace --run-ignored only -E 'test(/^likec4_/)'"]
fn likec4_docs_renders_every_view_and_embeds_them() {
    let ws = consumer_copy();
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_asbuilt"))
        .args(["docs", ws.root().to_str().unwrap(), "-o", "out"])
        .output()
        .unwrap();

    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!stderr.contains("no SVG"), "{stderr}");
    for view in ["index", "view_app", "view_e2e"] {
        assert!(
            ws.root().join(format!("out/views/{view}.svg")).is_file(),
            "{view}.svg"
        );
    }
    // A real render is inlined, its nodes classed by element kind, so
    // theme.css colors it for the page's scheme.
    let index = std::fs::read_to_string(ws.root().join("out/index.html")).unwrap();
    assert!(
        index.contains("class=\"c4\" data-view=\"index\""),
        "{index}"
    );
    assert!(index.contains("class=\"node c4-k-container\""), "{index}");
    assert!(index.contains("class=\"node c4-k-process\""), "{index}");
    let app = std::fs::read_to_string(ws.root().join("out/containers/app.html")).unwrap();
    assert!(app.contains("class=\"c4\" data-view=\"view_app\""), "{app}");
    assert!(app.contains("class=\"cluster c4-k-container\""), "{app}");
}

#[test]
#[ignore = "needs npx (Node) and network; run with: cargo nextest run --workspace --run-ignored only -E 'test(/^likec4_/)'"]
fn likec4_render_runs_the_package_asbuilt_toml_names() {
    // The pinned release repacked under a version no published LikeC4
    // has: the layout run looks for the configured version, so only an
    // install of this tarball can render.
    let ws = consumer_copy();
    let run = |program: &str, args: &[&str]| {
        let out = std::process::Command::new(program)
            .args(args)
            .current_dir(ws.root())
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(0), "{program} {args:?}: {out:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    let packed = run(
        if cfg!(windows) { "npm.cmd" } else { "npm" },
        &["pack", &asbuilt::likec4_package()],
    );
    run("tar", &["-xzf", packed.trim()]);
    let manifest = ws.root().join("package/package.json");
    let pinned = format!("\"version\": \"{}\"", asbuilt::LIKEC4_VERSION);
    let text = std::fs::read_to_string(&manifest).unwrap();
    assert_eq!(text.matches(&pinned).count(), 1, "{text}");
    std::fs::write(
        &manifest,
        text.replace(&pinned, "\"version\": \"0.0.0-asbuilt-test\""),
    )
    .unwrap();
    run("tar", &["-czf", "likec4-test.tgz", "package"]);
    let config = ws.root().join("asbuilt.toml");
    let mut toml = std::fs::read_to_string(&config).unwrap();
    toml.push_str(
        "\n[likec4]\npackage = \"./likec4-test.tgz\"\nversion = \"0.0.0-asbuilt-test\"\n",
    );
    std::fs::write(&config, toml).unwrap();

    let out = std::process::Command::new(env!("CARGO_BIN_EXE_asbuilt"))
        .args(["render"])
        .arg(ws.root())
        .output()
        .unwrap();

    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(
        (out.status.code(), stderr.contains("likec4-test.tgz")),
        (Some(0), true),
        "{stderr}"
    );
}

#[test]
#[ignore = "needs npx (Node) and network; run with: cargo nextest run --workspace --run-ignored only -E 'test(/^likec4_/)'"]
fn likec4_docs_hover_reads_a_description_the_render_cuts_in_full() {
    let ws = consumer_with_a_long_description();

    asbuilt_ok(&ws, &["docs", "-o", "out"]);

    let app = std::fs::read_to_string(ws.root().join("out/containers/app.html")).unwrap();
    assert!(
        app.contains(&format!("<title>app.server\n\n{LONG}</title>")),
        "{app}"
    );
}

#[test]
#[ignore = "needs npx (Node) and network; run with: cargo nextest run --workspace --run-ignored only -E 'test(/^likec4_/)'"]
fn likec4_docs_draws_a_declared_diff_on_the_curated_views_page() {
    let repo = GitRepo::new();
    let ws = repo.workspace();
    ws.copy_from(&Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/consumer"));
    ws.write(
        "docs/architecture/views.c4",
        "views {\n  view parts of app {\n    include *\n  }\n  view whole {\n    include *\n  }\n}\n",
    );
    repo.commit_all("the fixture and two curated views");
    ws.write(
        "app/src/lib.rs",
        "//! The app.\n\npub mod client;\npub mod server;\npub mod store;\n",
    );
    ws.write("app/src/store.rs", "//! Keeps state.\n");
    asbuilt_ok(ws, &["survey"]);
    ws.append(
        "asbuilt.toml",
        "\n[docs]\n\n[[docs.diff]]\nview = \"parts\"\nfrom = \"HEAD\"\n",
    );

    asbuilt_ok(ws, &["docs", "-o", "out"]);

    let page = std::fs::read_to_string(ws.root().join("out/views.html")).unwrap();
    let (before, rest) = page
        .split_once("<section class=\"view-diff\"")
        .unwrap_or_else(|| panic!("no diff section: {page}"));
    let (section, after) = rest.split_once("</section>").unwrap();
    assert!(
        section.contains("asbuilt-added\">\n<title>app.store"),
        "{section}"
    );
    for outside in [before, after] {
        assert!(
            !outside.contains("asbuilt-"),
            "a mark outside the diff: {outside}"
        );
    }
}

#[test]
#[ignore = "needs npx (Node) and network; run with: cargo nextest run --workspace --run-ignored only -E 'test(/^likec4_/)'"]
fn likec4_render_marks_a_description_it_cuts_with_an_ellipsis() {
    // Renders with the LikeC4 this repo's own renders run, so the docs
    // keep the mark when `[likec4]` goes and the pin moves to a release
    // with it.
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let package = Package::from_config(Config::load(&root).unwrap().likec4.as_ref(), &root);
    let model = Model {
        elements: vec![Element {
            description: Some(LONG.to_string()),
            ..element("app", ElementKind::Container)
        }],
        ..Default::default()
    };

    let dot = rendered(&package, &model, "index").replace("<BR/>", " ");

    let start = dot
        .find("Talks to the driver over")
        .unwrap_or_else(|| panic!("{dot}"));
    let end = start
        + dot[start..]
            .find("</FONT>")
            .unwrap_or_else(|| panic!("{dot}"));
    let shown = &dot[start..end];
    assert!(
        shown
            .strip_suffix('…')
            .map(str::trim_end)
            .is_some_and(|kept| kept.len() < LONG.len() && LONG.starts_with(kept)),
        "{shown}"
    );
}

/// A PATH whose first directory holds links to the `node` and `npx` the
/// test process finds and a `dot` that leaves `marker` behind if it is
/// ever run, then the system directories npm needs (it spawns `sh`). A
/// Graphviz installed there is never reached: the stub comes first.
#[cfg(unix)]
fn path_with_a_tripwire_dot(ws: &Workspace, marker: &Path) -> std::ffi::OsString {
    use std::os::unix::fs::PermissionsExt;

    let bin = ws.root().join("tripwire-bin");
    std::fs::create_dir_all(&bin).unwrap();
    let path = std::env::var_os("PATH").expect("a PATH to find node on");
    for program in ["node", "npx"] {
        let found = std::env::split_paths(&path)
            .map(|dir| dir.join(program))
            .find(|candidate| candidate.is_file())
            .unwrap_or_else(|| panic!("{program} is not on PATH"));
        std::os::unix::fs::symlink(&found, bin.join(program)).unwrap();
    }
    let dot = ws.write(
        "tripwire-bin/dot",
        &format!("#!/bin/sh\ntouch '{}'\nexit 1\n", marker.display()),
    );
    std::fs::set_permissions(&dot, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::env::join_paths([bin.as_path(), Path::new("/usr/bin"), Path::new("/bin")]).unwrap()
}

#[cfg(unix)]
#[test]
#[ignore = "needs npx (Node) and network; run with: cargo nextest run --workspace --run-ignored only -E 'test(/^likec4_/)'"]
fn likec4_render_never_runs_a_system_dot() {
    let ws = consumer_copy();
    let marker = ws.root().join("dot-ran");
    let path = path_with_a_tripwire_dot(&ws, &marker);

    let out = std::process::Command::new(env!("CARGO_BIN_EXE_asbuilt"))
        .args(["render", ws.root().to_str().unwrap()])
        .env("PATH", &path)
        .output()
        .unwrap();

    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(!marker.exists(), "render ran `dot`");
}

#[test]
#[ignore = "needs npx (Node) and network; run with: cargo nextest run --workspace --run-ignored only -E 'test(/^likec4_/)'"]
fn likec4_the_layout_run_names_the_view_graphviz_cannot_lay_out() {
    let ws = Workspace::new();
    let module = ws.write(likec4::LAYOUT_MODULE_FILE, likec4::LAYOUT_MODULE);
    ws.write("views/index.dot", "digraph { a -> b }");
    ws.write("views/view_broken.dot", "digraph { a -> }");

    let result = likec4::run_program(
        likec4::npx_program(),
        &likec4::layout_args(&Package::pinned(), &module, &ws.root().join("views")),
    );

    match result {
        Err(likec4::LikeC4Error::Failed { status, output, .. }) => {
            assert!(output.contains("view_broken.dot"), "got {output:?}");
            assert_eq!(
                status, "exit status: 1",
                "the layout failure's code, not setup's 2"
            );
        }
        other => panic!("expected Failed, got {other:?}"),
    }
}
