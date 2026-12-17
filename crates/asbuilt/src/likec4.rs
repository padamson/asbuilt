//! The `npx likec4` calls, to the pinned release or the package
//! `[likec4]` names, and the layout run that draws its views with the
//! WebAssembly Graphviz LikeC4 ships. Everything downstream of
//! the model is LikeC4's; this module runs it and reports what it said.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;

use asbuilt_core::LikeC4Config;
use asbuilt_core::svg::{DrawnRelations, Ends};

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
    /// The file of drawn relations in a render directory is not one
    /// `render` wrote.
    #[error(
        "{path} is not the record of drawn relations `asbuilt render` writes ({source}); run `asbuilt render` to rewrite it"
    )]
    Edges {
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

/// The LikeC4 a run uses: what `npx` installs, and the version it
/// reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Package {
    pub spec: String,
    pub version: String,
}

impl Package {
    /// The release asbuilt pins.
    pub fn pinned() -> Self {
        Self {
            spec: likec4_package(),
            version: LIKEC4_VERSION.to_string(),
        }
    }

    /// The package `asbuilt.toml`'s `[likec4]` names, a path starting
    /// with `.` taken from `base`, the config file's directory; or the
    /// pinned release without one.
    pub fn from_config(config: Option<&LikeC4Config>, base: &Path) -> Self {
        match config {
            Some(config) => Self {
                spec: if config.package.starts_with('.') {
                    path_str(&base.join(&config.package)).to_string()
                } else {
                    config.package.clone()
                },
                version: config.version.clone(),
            },
            None => Self::pinned(),
        }
    }
}

/// The arguments that run `package`'s `likec4`: `--yes -p <package>
/// likec4` followed by `args`. Through `-p`, since `npx` runs a bare
/// tarball path as a file rather than installing it.
pub fn npx_args(package: &Package, args: &[&str]) -> Vec<String> {
    let mut all = vec![
        "--yes".to_string(),
        "-p".to_string(),
        package.spec.clone(),
        "likec4".to_string(),
    ];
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

/// Run `npx --yes -p <package> likec4 <args>`.
pub fn run(package: &Package, args: &[&str]) -> Result<String, LikeC4Error> {
    run_program(npx_program(), &npx_args(package, args))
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
pub fn validate(package: &Package, dir: &Path) -> Result<(), LikeC4Error> {
    run(package, &validate_args(dir)).map(|_| ())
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
pub fn export_json(package: &Package, dir: &Path, out: &Path) -> Result<(), LikeC4Error> {
    run(package, &export_json_args(dir, out))?;
    let mut value = read_json(out)?;
    normalize(&mut value);
    std::fs::write(out, pretty_json(&value)).map_err(io_error(out))
}

/// The JSON in the file at `path`.
fn read_json(path: &Path) -> Result<serde_json::Value, LikeC4Error> {
    let text = std::fs::read_to_string(path).map_err(io_error(path))?;
    serde_json::from_str(&text).map_err(|source| LikeC4Error::Json {
        path: path.to_path_buf(),
        source,
    })
}

/// `value` pretty-printed, ending in a newline.
fn pretty_json(value: &serde_json::Value) -> String {
    let mut text = serde_json::to_string_pretty(value).expect("a Value serializes");
    text.push('\n');
    text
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

/// The file a render writes beside its views: for each view, a
/// fingerprint of its `.dot` and the relations its edges draw. Named for
/// asbuilt, like [`RENDER_SCRATCH`], so it is no one else's file.
pub const DRAWN_FILE: &str = ".asbuilt-edges.json";

/// What a render recorded of one view: the relations its edges draw, and
/// the fingerprint of the `.dot` it drew them in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Drawn {
    dot: String,
    relations: DrawnRelations,
}

impl Drawn {
    /// The relations, when `dot` is the file the render recorded them
    /// for. `None` for any other, as when a render that writes no record
    /// has redrawn the view since.
    pub fn for_dot(self, dot: &str) -> Option<DrawnRelations> {
        (self.dot == fingerprint(dot)).then_some(self.relations)
    }
}

/// A fingerprint of `text` that is the same on every machine and in every
/// release: its 64-bit FNV-1a hash, in hex.
pub fn fingerprint(text: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in text.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// The file a render exports the computed model to, in its scratch
/// directory, to read what each view's edges draw.
const EXPORT_FILE: &str = "likec4.json";

/// The relations each view's edges draw, by view id, read off `likec4
/// export json`: each edge's ends and its relations' ends, as LikeC4 ids.
/// A view with an edge or a relation the export does not resolve is left
/// out whole, so nothing is said of it.
fn drawn_relations(export: &serde_json::Value) -> BTreeMap<String, DrawnRelations> {
    let id = |value: &serde_json::Value| value.as_str().map(str::to_string);
    let ends = |relation: &serde_json::Value| {
        Some((
            id(&relation["source"]["model"])?,
            id(&relation["target"]["model"])?,
        ))
    };
    let drawn_by = |edge: &serde_json::Value| {
        let relations = edge["relations"].as_array()?.iter();
        let drawn = relations
            .map(|r| ends(&export["relations"][r.as_str()?]))
            .collect::<Option<BTreeSet<Ends>>>()?;
        Some(((id(&edge["source"])?, id(&edge["target"])?), drawn))
    };
    let views = export["views"].as_object().into_iter().flatten();
    views
        .filter_map(|(view, computed)| {
            let edges = computed["edges"].as_array()?.iter();
            let drawn = edges.map(drawn_by).collect::<Option<DrawnRelations>>()?;
            Some((view.clone(), drawn))
        })
        .collect()
}

/// How [`DRAWN_FILE`] holds what a render recorded: by view id, the
/// fingerprint of the view's `.dot`, then each edge's ends with the ends
/// of the relations it draws.
type Recorded = BTreeMap<String, (String, Vec<(Ends, BTreeSet<Ends>)>)>;

/// What the render in `dir` recorded of each view, by view id; nothing
/// when it wrote no record, as a render by a release before this one.
pub fn read_drawn(dir: &Path) -> Result<BTreeMap<String, Drawn>, LikeC4Error> {
    let path = dir.join(DRAWN_FILE);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Err(err) => return Err(io_error(&path)(err)),
    };
    let recorded: Recorded =
        serde_json::from_str(&text).map_err(|source| LikeC4Error::Edges { path, source })?;
    Ok(recorded
        .into_iter()
        .map(|(view, (dot, edges))| {
            let relations = edges.into_iter().collect();
            (view, Drawn { dot, relations })
        })
        .collect())
}

/// The ES module that lays views out: run by `node` with a directory, it
/// loads the `@hpcc-js/wasm-graphviz` of the LikeC4 `npx -p` installed and
/// writes an SVG beside every `.dot` file in that directory.
pub const LAYOUT_MODULE: &str = include_str!("layout.mjs");

/// The file [`render`] writes [`LAYOUT_MODULE`] to, in its scratch
/// directory.
pub const LAYOUT_MODULE_FILE: &str = "layout.mjs";

/// The arguments of the layout run: `npx` with `package`, running
/// `node` on `module` over `dot_dir`, told the package's version so it
/// loads no other LikeC4's Graphviz.
pub fn layout_args(package: &Package, module: &Path, dot_dir: &Path) -> Vec<String> {
    vec![
        "--yes".to_string(),
        "-p".to_string(),
        package.spec.clone(),
        "node".to_string(),
        path_str(module).to_string(),
        path_str(dot_dir).to_string(),
        package.version.clone(),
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

/// Record in [`DRAWN_FILE`], in `scratch`, the relations the edges of
/// each view there draw, read off the model LikeC4 exported to `export`,
/// with the fingerprint of the view's `.dot`. A view the export does not
/// compute whole is not recorded.
fn write_drawn(scratch: &Path, export: &Path) -> Result<(), LikeC4Error> {
    let mut by_view = drawn_relations(&read_json(export)?);
    let mut recorded = Recorded::new();
    for dot in dot_files_in(scratch)? {
        let view = dot.file_stem().map(|s| s.to_string_lossy().into_owned());
        if let Some((view, drawn)) = view.and_then(|v| by_view.remove_entry(&v)) {
            let text = std::fs::read_to_string(&dot).map_err(io_error(&dot))?;
            recorded.insert(view, (fingerprint(&text), drawn.into_iter().collect()));
        }
    }
    let value = serde_json::to_value(&recorded).expect("strings serialize");
    let path = scratch.join(DRAWN_FILE);
    std::fs::write(&path, pretty_json(&value)).map_err(io_error(&path))
}

/// Move a finished render from `scratch` into `out_dir`. First the views
/// an earlier render made and this one did not are removed: a `.dot`
/// LikeC4 wrote and the `.svg` beside it. Then each new `.dot` and `.svg`
/// is moved in over any old copy, and so is [`DRAWN_FILE`], and `scratch`
/// is removed. Files a render did not make are never touched. Returns the
/// SVGs now in `out_dir`, sorted.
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
    let drawn = scratch.join(DRAWN_FILE);
    if drawn.is_file() {
        std::fs::rename(&drawn, out_dir.join(DRAWN_FILE)).map_err(io_error(&drawn))?;
    }
    std::fs::remove_dir_all(scratch).map_err(io_error(scratch))?;
    Ok(svgs)
}

/// Render every view of the model under `dir` to an SVG in `out_dir`:
/// `likec4 gen dot` into a scratch directory, `likec4 export json` for
/// the relations each view's edges draw (see [`read_drawn`]), one layout
/// run over every view there (see [`layout_args`]), then, only once every
/// view is laid out, [`replace_renders`]. A failed render leaves
/// `out_dir` as it was, the previous SVGs included, and removes a
/// directory it created. Returns the SVGs written, sorted. The `.dot`
/// files and [`DRAWN_FILE`] stay beside them.
pub fn render(package: &Package, dir: &Path, out_dir: &Path) -> Result<Vec<PathBuf>, LikeC4Error> {
    render_with(package, dir, out_dir, run_program)
}

/// [`render`], running each program through `run`.
fn render_with(
    package: &Package,
    dir: &Path,
    out_dir: &Path,
    mut run: impl FnMut(&str, &[String]) -> Result<String, LikeC4Error>,
) -> Result<Vec<PathBuf>, LikeC4Error> {
    let existed = out_dir.exists();
    let scratch = prepare_scratch(out_dir)?;
    let module = scratch.join(LAYOUT_MODULE_FILE);
    let export = scratch.join(EXPORT_FILE);
    let rendered = run(
        npx_program(),
        &npx_args(package, &gen_dot_args(dir, &scratch)),
    )
    .and_then(|_| {
        run(
            npx_program(),
            &npx_args(package, &export_json_args(dir, &export)),
        )
    })
    .and_then(|_| write_drawn(&scratch, &export))
    .and_then(|()| std::fs::write(&module, LAYOUT_MODULE).map_err(io_error(&module)))
    .and_then(|()| run(npx_program(), &layout_args(package, &module, &scratch)));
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

    fn a_fork() -> Package {
        Package {
            spec: "./likec4-fork.tgz".into(),
            version: "1.61.1-fork.1".into(),
        }
    }

    #[test]
    fn npx_args_pin_the_release_before_the_subcommand() {
        assert_eq!(
            npx_args(&Package::pinned(), &["validate", "x"]),
            ["--yes", "-p", &likec4_package(), "likec4", "validate", "x"]
        );
    }

    #[test]
    fn npx_args_run_the_package_they_are_given() {
        assert_eq!(
            npx_args(&a_fork(), &["validate", "x"]),
            [
                "--yes",
                "-p",
                "./likec4-fork.tgz",
                "likec4",
                "validate",
                "x"
            ]
        );
    }

    #[test]
    fn the_layout_run_installs_the_package_and_looks_for_its_version() {
        let args = layout_args(&a_fork(), Path::new("layout.mjs"), Path::new("views"));

        assert_eq!(
            args,
            [
                "--yes",
                "-p",
                "./likec4-fork.tgz",
                "node",
                "layout.mjs",
                "views",
                "1.61.1-fork.1"
            ]
        );
    }

    #[test]
    fn no_likec4_table_runs_the_pinned_release() {
        assert_eq!(
            Package::from_config(None, Path::new("repo")),
            Package::pinned()
        );
    }

    #[test]
    fn a_likec4_table_runs_its_package_at_its_version() {
        let config = LikeC4Config {
            package: "likec4@1.62.0".into(),
            version: "1.62.0".into(),
        };

        assert_eq!(
            Package::from_config(Some(&config), Path::new("repo")),
            Package {
                spec: "likec4@1.62.0".into(),
                version: "1.62.0".into(),
            }
        );
    }

    #[test]
    fn a_likec4_package_path_is_taken_from_the_config_file_s_directory() {
        let config = LikeC4Config {
            package: "./likec4-fork.tgz".into(),
            version: "1.61.1-fork.1".into(),
        };

        let spec = Package::from_config(Some(&config), Path::new("repo")).spec;

        assert_eq!(Path::new(&spec), Path::new("repo/likec4-fork.tgz"));
    }

    #[test]
    fn render_runs_every_call_through_the_package_it_is_given() {
        let out = tempfile::tempdir().unwrap();
        let mut fake = FakeNpx::drawing(&["index"]);

        render_with(
            &a_fork(),
            Path::new("docs/arch"),
            out.path(),
            |program, args| fake.run(program, args),
        )
        .unwrap();

        let specs: Vec<&str> = fake
            .calls
            .iter()
            .map(|(_, args)| args[2].as_str())
            .collect();
        assert_eq!(specs, ["./likec4-fork.tgz"; 3]);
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
    fn replace_renders_moves_the_drawn_relations_in_over_the_old() {
        let out = tempfile::tempdir().unwrap();
        let scratch = out.path().join(RENDER_SCRATCH);
        std::fs::write(out.path().join(DRAWN_FILE), "old").unwrap();
        write_view(&scratch, "index", "new");
        std::fs::write(scratch.join(DRAWN_FILE), "new").unwrap();

        replace_renders(&scratch, out.path()).unwrap();

        assert_eq!(
            std::fs::read_to_string(out.path().join(DRAWN_FILE)).unwrap(),
            "new"
        );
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
    /// a `.dot` per view into its `-o` directory, `likec4 export json`
    /// writes `export` to its `-o` file, and the layout run
    /// writes an SVG beside each one it finds in its directory, or fails
    /// with `layout_failure`. Records every call, and the module file's
    /// contents as the layout run found them.
    struct FakeNpx {
        views: Vec<&'static str>,
        export: String,
        layout_failure: Option<String>,
        calls: Vec<(String, Vec<String>)>,
        module_seen: Option<String>,
    }

    impl FakeNpx {
        fn drawing(views: &[&'static str]) -> Self {
            Self {
                views: views.to_vec(),
                export: "{}".to_string(),
                layout_failure: None,
                calls: Vec::new(),
                module_seen: None,
            }
        }

        fn run(&mut self, program: &str, args: &[String]) -> Result<String, LikeC4Error> {
            self.calls.push((program.to_string(), args.to_vec()));
            let out = || Path::new(&args[args.iter().position(|a| a == "-o").unwrap() + 1]);
            if args.iter().any(|a| a == "gen") {
                let out = out();
                for view in &self.views {
                    write_dot(out, view);
                }
                return Ok(String::new());
            }
            if args.iter().any(|a| a == "export") {
                std::fs::write(out(), &self.export).unwrap();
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
        render_with(
            &Package::pinned(),
            Path::new("docs/arch"),
            out,
            |program, args| fake.run(program, args),
        )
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

        let gen_dot = npx_args(
            &Package::pinned(),
            &gen_dot_args(Path::new("docs/arch"), &scratch),
        );
        let export = npx_args(
            &Package::pinned(),
            &export_json_args(Path::new("docs/arch"), &scratch.join(EXPORT_FILE)),
        );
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
                (npx_program().to_string(), export),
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
            3,
            "gen dot, export json, and one layout run: {:?}",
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
            BTreeSet::from([DRAWN_FILE.into(), "index.dot".into(), "index.svg".into()])
        );
    }

    /// What the render in `out` recorded for each view, read against the
    /// `.dot` now beside it.
    fn drawn_beside_its_dot(out: &Path) -> BTreeMap<String, Option<DrawnRelations>> {
        read_drawn(out)
            .unwrap()
            .into_iter()
            .map(|(view, drawn)| {
                let dot = std::fs::read_to_string(out.join(format!("{view}.dot"))).unwrap();
                (view, drawn.for_dot(&dot))
            })
            .collect()
    }

    #[test]
    fn render_records_the_relations_each_view_s_edges_draw() {
        let out = tempfile::tempdir().unwrap();
        let mut fake = FakeNpx::drawing(&["core", "index"]);
        fake.export = export().to_string();

        render_faked(&mut fake, out.path()).unwrap();

        let recorded = exported()
            .into_iter()
            .map(|(view, drawn)| (view, Some(drawn)));
        assert_eq!(drawn_beside_its_dot(out.path()), recorded.collect());
    }

    #[test]
    fn what_a_render_recorded_is_not_read_for_a_dot_drawn_since() {
        let out = tempfile::tempdir().unwrap();
        let mut fake = FakeNpx::drawing(&["core"]);
        fake.export = export().to_string();
        render_faked(&mut fake, out.path()).unwrap();
        std::fs::write(out.path().join("core.dot"), "digraph { redrawn }").unwrap();

        let drawn = drawn_beside_its_dot(out.path());

        assert_eq!(drawn, BTreeMap::from([("core".to_string(), None)]));
    }

    #[test]
    fn a_view_the_export_computes_and_gen_dot_did_not_draw_is_not_recorded() {
        let out = tempfile::tempdir().unwrap();
        let mut fake = FakeNpx::drawing(&["core"]);
        fake.export = export().to_string();

        render_faked(&mut fake, out.path()).unwrap();

        let recorded: Vec<String> = read_drawn(out.path()).unwrap().into_keys().collect();
        assert_eq!(recorded, ["core"]);
    }

    #[test]
    fn a_fingerprint_is_the_text_s_fnv_1a_hash() {
        // The published 64-bit FNV-1a test vector for "a".
        assert_eq!(fingerprint("a"), "af63dc4c8601ec8c");
    }

    #[test]
    fn an_export_that_is_not_json_fails_render_naming_it() {
        let out = tempfile::tempdir().unwrap();
        let mut fake = FakeNpx::drawing(&["index"]);
        fake.export = "not json".to_string();

        match render_faked(&mut fake, out.path()) {
            Err(LikeC4Error::Json { path, .. }) => {
                assert_eq!(path.file_name().unwrap(), EXPORT_FILE)
            }
            other => panic!("expected Json, got {other:?}"),
        }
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

    /// An export in the shape `likec4 export json` writes, cut to what
    /// [`drawn_relations`] reads: `core` excludes `names`, so its edge
    /// `app->lib` draws one of the two relations between them, and `index`
    /// draws both.
    fn export() -> serde_json::Value {
        serde_json::json!({
            "relations": {
                "r1": { "source": { "model": "app.server" }, "target": { "model": "lib.util" }, "kind": "calls" },
                "r2": { "source": { "model": "app.view_" }, "target": { "model": "lib.util" }, "kind": "names" }
            },
            "views": {
                "core": { "edges": [ { "id": "e1", "source": "app", "target": "lib", "relations": ["r1"] } ] },
                "index": { "edges": [ { "id": "e2", "source": "app", "target": "lib", "relations": ["r1", "r2"] } ] }
            }
        })
    }

    type Pair<'a> = (&'a str, &'a str);

    fn drawn(edges: &[(Pair, &[Pair])]) -> DrawnRelations {
        let owned = |(a, b): &Pair| (a.to_string(), b.to_string());
        edges
            .iter()
            .map(|(ends, relations)| (owned(ends), relations.iter().map(owned).collect()))
            .collect()
    }

    /// What [`export`] says each view's edges draw.
    fn exported() -> BTreeMap<String, DrawnRelations> {
        BTreeMap::from([
            (
                "core".to_string(),
                drawn(&[(("app", "lib"), &[("app.server", "lib.util")])]),
            ),
            (
                "index".to_string(),
                drawn(&[(
                    ("app", "lib"),
                    &[("app.server", "lib.util"), ("app.view_", "lib.util")],
                )]),
            ),
        ])
    }

    #[test]
    fn each_view_s_edges_draw_the_relations_the_export_lists_for_them() {
        assert_eq!(drawn_relations(&export()), exported());
    }

    #[test]
    fn a_view_with_a_relation_the_export_cannot_resolve_is_not_recorded() {
        let mut export = export();
        export["views"]["core"]["edges"][0]["relations"] = serde_json::json!(["r1", "gone"]);

        let recorded: Vec<String> = drawn_relations(&export).into_keys().collect();

        assert_eq!(recorded, ["index"]);
    }

    #[test]
    fn a_view_with_an_edge_missing_an_end_is_not_recorded() {
        let mut export = export();
        export["views"]["index"]["edges"][0]
            .as_object_mut()
            .unwrap()
            .remove("target");

        let recorded: Vec<String> = drawn_relations(&export).into_keys().collect();

        assert_eq!(recorded, ["core"]);
    }

    #[test]
    fn drawn_relations_that_cannot_be_read_are_an_error_naming_the_file() {
        // A directory where the file belongs: an error other than
        // NotFound, which is not a render made without the file.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(DRAWN_FILE);
        std::fs::create_dir(&path).unwrap();

        match read_drawn(dir.path()) {
            Err(LikeC4Error::Io { path: named, .. }) => assert_eq!(named, path),
            other => panic!("expected Io, got {other:?}"),
        }
    }

    #[test]
    fn a_render_made_without_the_drawn_relations_has_none() {
        let dir = tempfile::tempdir().unwrap();

        let read = read_drawn(dir.path()).unwrap();

        assert_eq!(read, BTreeMap::new());
    }

    #[test]
    fn drawn_relations_in_another_shape_are_an_error_naming_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(DRAWN_FILE);
        std::fs::write(&path, "{\"edges\": [{\"from\": \"a\", \"to\": \"b\"}]}").unwrap();

        match read_drawn(dir.path()) {
            Err(LikeC4Error::Edges { path: named, .. }) => assert_eq!(named, path),
            other => panic!("expected Edges, got {other:?}"),
        }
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

        match render_with(&Package::pinned(), Path::new("."), &out, never_run) {
            Err(LikeC4Error::Io { path, .. }) => assert_eq!(path, out.join(RENDER_SCRATCH)),
            other => panic!("expected Io, got {other:?}"),
        }
    }
}
