//! The pinned `npx likec4` calls, and the layout run that draws its views
//! with the WebAssembly Graphviz LikeC4 ships. Everything downstream of
//! the model is LikeC4's; this module runs it and reports what it said.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::{LIKEC4_VERSION, likec4_package};

/// Why a LikeC4 or layout call did not succeed.
#[derive(Debug, thiserror::Error)]
pub enum LikeC4Error {
    /// The program could not be started at all (no Node).
    #[error("could not run `{command}`: {source}")]
    NotRunnable {
        command: String,
        #[source]
        source: std::io::Error,
    },
    /// It ran and reported a problem; `output` is what it printed.
    #[error("`{command}` failed with {status}:\n{output}")]
    Failed {
        command: String,
        status: String,
        output: String,
    },
    #[error("reading or writing {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("{path} is not the JSON likec4 was expected to write: {source}")]
    Json {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
}

/// What turns an I/O failure on `path` into [`LikeC4Error::Io`].
fn io_error(path: &Path) -> impl FnOnce(std::io::Error) -> LikeC4Error {
    let path = path.to_path_buf();
    move |source| LikeC4Error::Io { path, source }
}

/// The `npx` executable for this platform.
pub fn npx_program() -> &'static str {
    if cfg!(windows) { "npx.cmd" } else { "npx" }
}

/// The arguments that select the pinned LikeC4: `--yes likec4@<pinned>`
/// followed by `args`.
pub fn npx_args(args: &[&str]) -> Vec<String> {
    let mut all = vec!["--yes".to_string(), likec4_package()];
    all.extend(args.iter().map(|s| s.to_string()));
    all
}

/// Run `program args...` and fold a non-zero exit into an error carrying
/// the combined output. Public so the tests can drive it with a program
/// every machine has.
pub fn run_program(program: &str, args: &[String]) -> Result<String, LikeC4Error> {
    let command = format!("{program} {}", args.join(" "));
    let output = Command::new(program)
        .args(args)
        .output()
        .map_err(|source| LikeC4Error::NotRunnable {
            command: command.clone(),
            source,
        })?;
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    if !output.status.success() {
        return Err(LikeC4Error::Failed {
            command,
            status: output.status.to_string(),
            output: format!("{stdout}{stderr}"),
        });
    }
    Ok(format!("{stdout}{stderr}"))
}

/// Run `npx --yes likec4@<pinned> <args>`.
pub fn run(args: &[&str]) -> Result<String, LikeC4Error> {
    run_program(npx_program(), &npx_args(args))
}

fn path_str(path: &Path) -> &str {
    path.to_str().expect("a UTF-8 path to hand to a subprocess")
}

/// The arguments of `likec4 validate` over the `.c4` files under `dir`.
/// LikeC4 merges every file under a path into one model, so validate
/// one model's directory at a time.
pub fn validate_args(dir: &Path) -> Vec<&str> {
    vec!["validate", "--no-layout", path_str(dir)]
}

/// `likec4 validate` over `dir`.
pub fn validate(dir: &Path) -> Result<(), LikeC4Error> {
    run(&validate_args(dir)).map(|_| ())
}

/// The arguments of `likec4 export json`: no layout (layout is not
/// deterministic and not the point), pretty-printed, to `out`.
pub fn export_json_args<'a>(dir: &'a Path, out: &'a Path) -> Vec<&'a str> {
    vec![
        "export",
        "json",
        "--skip-layout",
        "--pretty",
        "-o",
        path_str(out),
        path_str(dir),
    ]
}

/// Strip every `links[].relative`, an absolute `file://` URL of the
/// exporting checkout, which is the one thing in the export that
/// differs between machines. Everything else is left as is.
///
/// ```
/// let mut value = serde_json::json!({
///     "elements": {
///         "app": { "links": [{ "url": "./crates/app", "relative": "file:///home/x/crates/app" }] }
///     }
/// });
/// asbuilt::likec4::normalize(&mut value);
/// assert_eq!(value["elements"]["app"]["links"][0], serde_json::json!({ "url": "./crates/app" }));
/// ```
pub fn normalize(value: &mut serde_json::Value) {
    use serde_json::Value;
    match value {
        Value::Object(map) => {
            if let Some(Value::Array(links)) = map.get_mut("links") {
                for link in links.iter_mut() {
                    if let Value::Object(link) = link {
                        link.remove("relative");
                    }
                }
            }
            for child in map.values_mut() {
                normalize(child);
            }
        }
        Value::Array(items) => {
            for child in items {
                normalize(child);
            }
        }
        _ => {}
    }
}

/// `likec4 export json` over `dir` into `out`, normalized so the file is
/// the same on every machine.
pub fn export_json(dir: &Path, out: &Path) -> Result<(), LikeC4Error> {
    run(&export_json_args(dir, out))?;
    let text = std::fs::read_to_string(out).map_err(io_error(out))?;
    let mut value: serde_json::Value =
        serde_json::from_str(&text).map_err(|source| LikeC4Error::Json {
            path: out.to_path_buf(),
            source,
        })?;
    normalize(&mut value);
    let mut pretty = serde_json::to_string_pretty(&value).expect("a Value serializes");
    pretty.push('\n');
    std::fs::write(out, pretty).map_err(io_error(out))
}

/// The arguments of `likec4 gen dot`: one Graphviz file per view into
/// `out_dir`.
pub fn gen_dot_args<'a>(dir: &'a Path, out_dir: &'a Path) -> Vec<&'a str> {
    vec!["gen", "dot", "-o", path_str(out_dir), path_str(dir)]
}

/// The `.dot` files directly under `dir`, sorted.
pub fn dot_files_in(dir: &Path) -> Result<Vec<PathBuf>, LikeC4Error> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .map_err(io_error(dir))?
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|e| e == "dot"))
        .collect();
    files.sort();
    Ok(files)
}

/// The ES module that lays views out: run by `node` with a directory, it
/// loads the `@hpcc-js/wasm-graphviz` of the LikeC4 `npx -p` installed and
/// writes an SVG beside every `.dot` file in that directory.
pub const LAYOUT_MODULE: &str = include_str!("layout.mjs");

/// The file [`render`] writes [`LAYOUT_MODULE`] to, in its scratch
/// directory.
pub const LAYOUT_MODULE_FILE: &str = "layout.mjs";

/// The arguments of the layout run: `npx` with the pinned LikeC4,
/// running `node` on `module` over `dot_dir`, told the pinned version so
/// it loads no other LikeC4's Graphviz.
pub fn layout_args(module: &Path, dot_dir: &Path) -> Vec<String> {
    vec![
        "--yes".to_string(),
        "-p".to_string(),
        likec4_package(),
        "node".to_string(),
        path_str(module).to_string(),
        path_str(dot_dir).to_string(),
        LIKEC4_VERSION.to_string(),
    ]
}

/// The directory a render writes into, inside its output directory so
/// the final moves are renames on one filesystem. Never a view: views are
/// files with an extension.
pub const RENDER_SCRATCH: &str = ".asbuilt-render";

/// The scratch directory under `out_dir`, created empty: anything a
/// crashed earlier run left there is removed.
pub fn prepare_scratch(out_dir: &Path) -> Result<PathBuf, LikeC4Error> {
    let scratch = out_dir.join(RENDER_SCRATCH);
    if scratch.exists() {
        std::fs::remove_dir_all(&scratch).map_err(io_error(&scratch))?;
    }
    std::fs::create_dir_all(&scratch).map_err(io_error(&scratch))?;
    Ok(scratch)
}

/// Whether `path` is a Graphviz file `likec4 gen dot` wrote: LikeC4 names
/// the view in a `likec4_viewId` graph attribute.
pub fn is_likec4_dot(path: &Path) -> bool {
    std::fs::read_to_string(path).is_ok_and(|text| text.contains("likec4_viewId="))
}

/// Move a finished render from `scratch` into `out_dir`. First the views
/// an earlier render made and this one did not are removed: a `.dot`
/// LikeC4 wrote and the `.svg` beside it. Then each new `.dot` and `.svg`
/// is moved in over any old copy, and `scratch` is removed. Files a
/// render did not make are never touched. Returns the SVGs now in
/// `out_dir`, sorted.
pub fn replace_renders(scratch: &Path, out_dir: &Path) -> Result<Vec<PathBuf>, LikeC4Error> {
    let stem = |path: &Path| path.file_stem().map(|s| s.to_string_lossy().into_owned());
    let fresh: BTreeSet<String> = dot_files_in(scratch)?
        .iter()
        .filter_map(|p| stem(p))
        .collect();
    for old in dot_files_in(out_dir)? {
        let made_earlier = stem(&old).is_some_and(|name| !fresh.contains(&name));
        if made_earlier && is_likec4_dot(&old) {
            std::fs::remove_file(&old).map_err(io_error(&old))?;
            let svg = old.with_extension("svg");
            if svg.is_file() {
                std::fs::remove_file(&svg).map_err(io_error(&svg))?;
            }
        }
    }
    let mut svgs = Vec::new();
    for name in &fresh {
        for ext in ["dot", "svg"] {
            let from = scratch.join(format!("{name}.{ext}"));
            std::fs::rename(&from, out_dir.join(format!("{name}.{ext}")))
                .map_err(io_error(&from))?;
        }
        svgs.push(out_dir.join(format!("{name}.svg")));
    }
    std::fs::remove_dir_all(scratch).map_err(io_error(scratch))?;
    Ok(svgs)
}

/// Render every view of the model under `dir` to an SVG in `out_dir`:
/// `likec4 gen dot` into a scratch directory, one layout run over every
/// view there (see [`layout_args`]), then, only once every view is laid
/// out, [`replace_renders`]. A failed render leaves `out_dir` as it was,
/// the previous SVGs included, and removes a directory it created.
/// Returns the SVGs written, sorted. The `.dot` files stay beside them.
pub fn render(dir: &Path, out_dir: &Path) -> Result<Vec<PathBuf>, LikeC4Error> {
    render_with(dir, out_dir, run_program)
}

/// [`render`], running each program through `run`.
fn render_with(
    dir: &Path,
    out_dir: &Path,
    mut run: impl FnMut(&str, &[String]) -> Result<String, LikeC4Error>,
) -> Result<Vec<PathBuf>, LikeC4Error> {
    let existed = out_dir.exists();
    let scratch = prepare_scratch(out_dir)?;
    let module = scratch.join(LAYOUT_MODULE_FILE);
    let rendered = run(npx_program(), &npx_args(&gen_dot_args(dir, &scratch)))
        .and_then(|_| std::fs::write(&module, LAYOUT_MODULE).map_err(io_error(&module)))
        .and_then(|()| run(npx_program(), &layout_args(&module, &scratch)));
    if let Err(err) = rendered {
        // The primary error is the one to report; cleanup is best effort.
        let _ = std::fs::remove_dir_all(&scratch);
        if !existed {
            let _ = std::fs::remove_dir(out_dir);
        }
        return Err(err);
    }
    replace_renders(&scratch, out_dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    // `cargo` is on every machine that runs these tests, and it is the
    // only program the driver for this crate can count on. It stands in
    // for `npx` here so the exit-status handling is tested without Node;
    // the `likec4_` tests cover the real call.

    #[test]
    fn a_program_that_exits_zero_yields_its_output() {
        let out = run_program("cargo", &["--version".to_string()]).unwrap();
        assert!(out.starts_with("cargo "), "got {out:?}");
    }

    #[test]
    fn a_program_that_exits_non_zero_is_failed_with_its_output_and_command() {
        let args = vec!["no-such-subcommand-xyzzy".to_string()];
        match run_program("cargo", &args) {
            Err(LikeC4Error::Failed {
                command,
                status,
                output,
            }) => {
                assert_eq!(command, "cargo no-such-subcommand-xyzzy");
                assert!(!status.is_empty());
                assert!(
                    output.contains("no-such-subcommand-xyzzy"),
                    "got {output:?}"
                );
            }
            other => panic!("expected Failed, got {other:?}"),
        }
    }

    #[test]
    fn a_program_that_does_not_exist_is_not_runnable_and_names_the_command() {
        match run_program("no-such-program-xyzzy", &[]) {
            Err(LikeC4Error::NotRunnable { command, .. }) => {
                assert_eq!(command, "no-such-program-xyzzy ");
            }
            other => panic!("expected NotRunnable, got {other:?}"),
        }
    }

    #[test]
    fn the_npx_program_is_npx_with_the_platform_suffix() {
        let expected = if cfg!(windows) { "npx.cmd" } else { "npx" };
        assert_eq!(npx_program(), expected);
    }

    #[test]
    fn npx_args_pin_the_release_before_the_subcommand() {
        assert_eq!(
            npx_args(&["validate", "x"]),
            ["--yes", &likec4_package(), "validate", "x"]
        );
    }

    #[test]
    fn validate_args_disable_layout_and_end_with_the_directory() {
        assert_eq!(
            validate_args(Path::new("docs/arch")),
            ["validate", "--no-layout", "docs/arch"]
        );
    }

    #[test]
    fn export_json_args_skip_layout_pretty_print_and_name_the_output_before_the_directory() {
        assert_eq!(
            export_json_args(Path::new("docs/arch"), Path::new("out.json")),
            [
                "export",
                "json",
                "--skip-layout",
                "--pretty",
                "-o",
                "out.json",
                "docs/arch"
            ]
        );
    }

    /// A `.dot` as `likec4 gen dot` writes it, naming its view.
    fn write_dot(dir: &Path, name: &str) {
        std::fs::write(
            dir.join(format!("{name}.dot")),
            format!("digraph {{ graph [likec4_viewId={name}]; }}"),
        )
        .unwrap();
    }

    /// A render as the layout run leaves it: a LikeC4 `.dot` and its `.svg`.
    fn write_view(dir: &Path, name: &str, svg: &str) {
        std::fs::create_dir_all(dir).unwrap();
        write_dot(dir, name);
        std::fs::write(dir.join(format!("{name}.svg")), svg).unwrap();
    }

    #[test]
    fn replace_renders_moves_the_new_views_in_over_the_old_and_returns_them() {
        let out = tempfile::tempdir().unwrap();
        let scratch = out.path().join(RENDER_SCRATCH);
        write_view(out.path(), "index", "old");
        write_view(&scratch, "index", "new");
        write_view(&scratch, "view_app", "new");

        let svgs = replace_renders(&scratch, out.path()).unwrap();

        assert_eq!(
            svgs,
            [
                out.path().join("index.svg"),
                out.path().join("view_app.svg")
            ]
        );
        assert_eq!(
            std::fs::read_to_string(out.path().join("index.svg")).unwrap(),
            "new"
        );
        assert!(out.path().join("view_app.dot").is_file());
        assert!(!scratch.exists());
    }

    #[test]
    fn replace_renders_drops_a_view_an_earlier_render_made_and_this_one_did_not() {
        let out = tempfile::tempdir().unwrap();
        let scratch = out.path().join(RENDER_SCRATCH);
        write_view(out.path(), "gone", "old");
        write_view(&scratch, "index", "new");

        replace_renders(&scratch, out.path()).unwrap();

        assert!(!out.path().join("gone.dot").exists());
        assert!(!out.path().join("gone.svg").exists());
    }

    #[test]
    fn replace_renders_keeps_files_no_render_made() {
        let out = tempfile::tempdir().unwrap();
        let scratch = out.path().join(RENDER_SCRATCH);
        std::fs::write(out.path().join("logo.svg"), "<svg/>").unwrap();
        std::fs::write(out.path().join("notes.dot"), "digraph {}").unwrap();
        std::fs::write(out.path().join("notes.svg"), "<svg/>").unwrap();
        write_view(&scratch, "index", "new");

        replace_renders(&scratch, out.path()).unwrap();

        for kept in ["logo.svg", "notes.dot", "notes.svg"] {
            assert!(out.path().join(kept).is_file(), "{kept} was removed");
        }
    }

    #[test]
    fn prepare_scratch_removes_what_a_crashed_run_left() {
        let out = tempfile::tempdir().unwrap();
        write_view(&out.path().join(RENDER_SCRATCH), "stale", "old");

        let scratch = prepare_scratch(out.path()).unwrap();

        assert_eq!(scratch, out.path().join(RENDER_SCRATCH));
        assert_eq!(std::fs::read_dir(&scratch).unwrap().count(), 0);
    }

    #[test]
    fn prepare_scratch_creates_the_scratch_directory() {
        let out = tempfile::tempdir().unwrap();

        let scratch = prepare_scratch(out.path()).unwrap();

        assert!(scratch.is_dir(), "{} is not a directory", scratch.display());
    }

    /// Stands in for `npx` under [`render_with`]: `likec4 gen dot` writes
    /// a `.dot` per view into its `-o` directory, and the layout run
    /// writes an SVG beside each one it finds in its directory, or fails
    /// with `layout_failure`. Records every call, and the module file's
    /// contents as the layout run found them.
    struct FakeNpx {
        views: Vec<&'static str>,
        layout_failure: Option<String>,
        calls: Vec<(String, Vec<String>)>,
        module_seen: Option<String>,
    }

    impl FakeNpx {
        fn drawing(views: &[&'static str]) -> Self {
            Self {
                views: views.to_vec(),
                layout_failure: None,
                calls: Vec::new(),
                module_seen: None,
            }
        }

        fn run(&mut self, program: &str, args: &[String]) -> Result<String, LikeC4Error> {
            self.calls.push((program.to_string(), args.to_vec()));
            if args.iter().any(|a| a == "gen") {
                let out = Path::new(&args[args.iter().position(|a| a == "-o").unwrap() + 1]);
                for view in &self.views {
                    write_dot(out, view);
                }
                return Ok(String::new());
            }
            let [.., module, dot_dir, _version] = args else {
                panic!("a layout run without a module, a directory, and a version: {args:?}");
            };
            self.module_seen = std::fs::read_to_string(module).ok();
            if let Some(output) = &self.layout_failure {
                return Err(LikeC4Error::Failed {
                    command: format!("{program} {}", args.join(" ")),
                    status: "exit status: 1".to_string(),
                    output: output.clone(),
                });
            }
            for dot in dot_files_in(Path::new(dot_dir))? {
                std::fs::write(dot.with_extension("svg"), "<svg/>").unwrap();
            }
            Ok(String::new())
        }
    }

    fn render_faked(fake: &mut FakeNpx, out: &Path) -> Result<Vec<PathBuf>, LikeC4Error> {
        render_with(Path::new("docs/arch"), out, |program, args| {
            fake.run(program, args)
        })
    }

    fn strings(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn render_lays_out_with_the_pinned_wasm_graphviz() {
        let out = tempfile::tempdir().unwrap();
        let scratch = out.path().join(RENDER_SCRATCH);
        let mut fake = FakeNpx::drawing(&["index"]);

        render_faked(&mut fake, out.path()).unwrap();

        let gen_dot = npx_args(&gen_dot_args(Path::new("docs/arch"), &scratch));
        let layout = strings(&[
            "--yes",
            "-p",
            &format!("likec4@{LIKEC4_VERSION}"),
            "node",
            path_str(&scratch.join(LAYOUT_MODULE_FILE)),
            path_str(&scratch),
            LIKEC4_VERSION,
        ]);
        assert_eq!(
            fake.calls,
            [
                (npx_program().to_string(), gen_dot),
                (npx_program().to_string(), layout)
            ]
        );
    }

    #[test]
    fn every_view_is_laid_out_in_one_run() {
        let out = tempfile::tempdir().unwrap();
        let mut fake = FakeNpx::drawing(&["index", "view_a", "view_b"]);

        let svgs = render_faked(&mut fake, out.path()).unwrap();

        assert_eq!(
            fake.calls.len(),
            2,
            "gen dot and one layout run: {:?}",
            fake.calls
        );
        assert_eq!(
            svgs,
            ["index", "view_a", "view_b"].map(|v| out.path().join(format!("{v}.svg")))
        );
    }

    // The layout module names the view (`likec4_the_layout_run_names_the_
    // view_graphviz_cannot_lay_out` runs the real one); this holds render
    // to reporting that run's output as it is, not a summary of its own.
    #[test]
    fn a_view_that_fails_to_lay_out_fails_render_and_is_named() {
        let out = tempfile::tempdir().unwrap();
        let mut fake = FakeNpx::drawing(&["index", "view_b"]);
        let named = "Graphviz 16.1.0 could not lay out view_b.dot: syntax error in line 1\n";
        fake.layout_failure = Some(named.to_string());

        match render_faked(&mut fake, out.path()) {
            Err(LikeC4Error::Failed { output, .. }) => assert_eq!(output, named),
            other => panic!("expected Failed, got {other:?}"),
        }
    }

    #[test]
    fn a_failed_layout_leaves_the_previous_render_in_place() {
        let out = tempfile::tempdir().unwrap();
        write_view(out.path(), "index", "old");
        let mut fake = FakeNpx::drawing(&["index"]);
        fake.layout_failure = Some("could not lay out index.dot".to_string());

        render_faked(&mut fake, out.path()).unwrap_err();

        assert_eq!(
            std::fs::read_to_string(out.path().join("index.svg")).unwrap(),
            "old"
        );
        assert!(!out.path().join(RENDER_SCRATCH).exists());
    }

    #[test]
    fn a_failed_first_render_removes_the_directory_it_created() {
        let parent = tempfile::tempdir().unwrap();
        let out = parent.path().join("views");
        let mut fake = FakeNpx::drawing(&["index"]);
        fake.layout_failure = Some("could not lay out index.dot".to_string());

        render_faked(&mut fake, &out).unwrap_err();

        assert!(!out.exists());
    }

    #[test]
    fn the_layout_run_finds_the_layout_module_in_place() {
        let out = tempfile::tempdir().unwrap();
        let mut fake = FakeNpx::drawing(&["index"]);

        render_faked(&mut fake, out.path()).unwrap();

        assert_eq!(fake.module_seen.as_deref(), Some(LAYOUT_MODULE));
    }

    #[test]
    fn a_render_leaves_only_the_views_in_its_directory() {
        let out = tempfile::tempdir().unwrap();
        let mut fake = FakeNpx::drawing(&["index"]);

        render_faked(&mut fake, out.path()).unwrap();

        let entries: BTreeSet<String> = std::fs::read_dir(out.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            entries,
            BTreeSet::from(["index.dot".into(), "index.svg".into()])
        );
    }

    #[test]
    fn gen_dot_args_name_the_output_directory_before_the_model_directory() {
        assert_eq!(
            gen_dot_args(Path::new("docs/arch"), Path::new("docs/arch/views")),
            ["gen", "dot", "-o", "docs/arch/views", "docs/arch"]
        );
    }

    #[test]
    fn normalize_removes_relative_from_every_link_and_nothing_else() {
        let mut value = serde_json::json!({
            "elements": {
                "a": {
                    "title": "a",
                    "links": [
                        { "url": "./x", "relative": "file:///abs/x", "title": "t" },
                        { "url": "./y", "relative": "file:///abs/y" }
                    ]
                }
            },
            "views": [ { "nodes": [ { "links": [ { "url": "u", "relative": "r" } ] } ] } ],
            "relative": "not a link, stays"
        });
        normalize(&mut value);
        assert_eq!(
            value["elements"]["a"]["links"],
            serde_json::json!([{ "url": "./x", "title": "t" }, { "url": "./y" }])
        );
        assert_eq!(
            value["views"][0]["nodes"][0]["links"],
            serde_json::json!([{ "url": "u" }])
        );
        assert_eq!(value["relative"], "not a link, stays");
        assert_eq!(value["elements"]["a"]["title"], "a");
    }

    #[test]
    fn normalize_leaves_scalars_and_link_less_objects_alone() {
        let mut value = serde_json::json!({ "n": 1, "s": "x", "o": { "k": [1, 2] } });
        let before = value.clone();
        normalize(&mut value);
        assert_eq!(value, before);
    }

    #[test]
    fn dot_files_are_the_dot_extension_only_and_sorted() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["b.dot", "a.svg", "c.dot", "a.dot", "notes.txt"] {
            std::fs::write(dir.path().join(name), "").unwrap();
        }
        let names: Vec<String> = dot_files_in(dir.path())
            .unwrap()
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["a.dot", "b.dot", "c.dot"]);
    }

    #[test]
    fn a_render_whose_scratch_directory_cannot_be_made_is_an_io_error_naming_it() {
        // A path beneath a regular file cannot be created on any
        // platform; `/no/such/...` can, on Windows, under the drive root.
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a-file");
        std::fs::write(&file, "").unwrap();
        let out = file.join("views");
        let never_run = |program: &str, _: &[String]| -> Result<String, LikeC4Error> {
            panic!("{program} ran though its scratch directory could not be made")
        };

        match render_with(Path::new("."), &out, never_run) {
            Err(LikeC4Error::Io { path, .. }) => assert_eq!(path, out.join(RENDER_SCRATCH)),
            other => panic!("expected Io, got {other:?}"),
        }
    }
}
