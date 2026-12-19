//! The `asbuilt` command line: `survey` writes the model, `check` fails
//! when the committed one is stale, `conform` fails when the code breaks
//! the architecture declared in `asbuilt.toml`, `diff` names what changed
//! in the committed model between two revisions, `docs` writes the
//! documentation tree, and `validate`, `export json` and `render` hand the
//! model to the pinned LikeC4.

use std::path::PathBuf;

use clap::{Parser, Subcommand};

use asbuilt::commands::{self, EXIT_ERROR};

#[derive(Parser)]
#[command(
    name = "asbuilt",
    version = env!("CRATE_VERSION_WITH_BUILD"),
    about = "Keep a LikeC4 architecture model that describes the code as built"
)]
struct Cli {
    /// Read this config instead of `<root>/asbuilt.toml`.
    #[arg(long, global = true, value_name = "PATH")]
    config: Option<PathBuf>,

    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Survey the code base and write the model.
    Survey {
        /// The repository root; the current directory by default.
        root: Option<PathBuf>,
        /// Write here instead of the configured path (relative to the root).
        #[arg(short, long, value_name = "PATH")]
        output: Option<PathBuf>,
    },
    /// Survey in memory; if the committed model differs, print the diff, name what changed, and exit 1.
    Check {
        /// The repository root; the current directory by default.
        root: Option<PathBuf>,
        /// `text`: on drift, the diff on stdout and what changed with the
        /// verdict on stderr; `<model> is current` on stdout otherwise.
        /// `json`: one object on stdout with all of it.
        #[arg(long, value_enum, default_value_t = FormatArg::Text)]
        format: FormatArg,
    },
    /// Survey in memory, check the code against the architectures under `[conform]`, and report cycles among sibling modules; exit 1 on a broken rule, or on a cycle under `cycles = "error"`.
    Conform {
        /// The repository root; the current directory by default.
        root: Option<PathBuf>,
        /// `text`: each violation, cycle, and excused edge, then a
        /// paste-ready `[[conform.allow]]` or `[[conform.cycle_allow]]`
        /// entry for each, on stdout, with the verdict and any cycle
        /// warning on stderr; `<root> conforms to <architectures>` (or
        /// `declares no architecture`) on stdout otherwise. `json`: one
        /// object on stdout with all of it.
        #[arg(long, value_enum, default_value_t = FormatArg::Text)]
        format: FormatArg,
    },
    /// Name each element and relation added, removed, or changed in the committed model between two revisions (needs git).
    Diff {
        /// `<a>..<b>` compares the two commits; `<a>...<b>` compares
        /// their merge base with `<b>`. An empty side is `HEAD`.
        range: String,
        /// The repository root; the current directory by default.
        root: Option<PathBuf>,
        /// `text`: a heading naming the range and the commits compared,
        /// then a line per change, on stdout. `json`: one object on stdout
        /// with the commits, what changed, and the diff. `markdown`: the
        /// comment the action posts on a pull request, on stdout.
        #[arg(long, value_enum, default_value_t = DiffFormatArg::Text)]
        format: DiffFormatArg,
    },
    /// Run `likec4 validate` over the model directory (needs Node).
    Validate {
        /// The repository root; the current directory by default.
        root: Option<PathBuf>,
    },
    /// Export the model through LikeC4 (needs Node).
    Export {
        #[command(subcommand)]
        format: ExportFormat,
    },
    /// Write the documentation tree: pages from a fresh survey, diagrams
    /// from `render` (needs Node unless `--no-render`).
    Docs {
        /// The repository root; the current directory by default.
        root: Option<PathBuf>,
        /// Write here instead of `<model dir>/site` (relative to the root).
        #[arg(short, long, value_name = "DIR")]
        output: Option<PathBuf>,
        /// Reuse the SVGs under `<model dir>/views` instead of rendering.
        #[arg(long)]
        no_render: bool,
        /// The site title; `[docs] title`, else the root directory's name.
        #[arg(long, value_name = "TEXT")]
        title: Option<String>,
        /// A URL prefix that turns each path into a link; `[docs] source_url` by default.
        #[arg(long, value_name = "URL")]
        source_url: Option<String>,
        /// A link back to the hosting site on every page; `[docs] home_url` by default.
        #[arg(long, value_name = "URL")]
        home_url: Option<String>,
        /// The text of that link; `[docs] home_title`, else the URL.
        #[arg(long, value_name = "TEXT")]
        home_title: Option<String>,
        /// A stylesheet linked last on every page; `[docs] stylesheet` by default.
        #[arg(long, value_name = "URL")]
        stylesheet: Option<String>,
        /// Replace pages, stylesheets, or SVGs in the output directory that no earlier run wrote.
        #[arg(long)]
        force: bool,
        /// The scheme pages show before a visitor chooses: system, light, or dark; `[docs] color_scheme` by default.
        #[arg(long, value_name = "SCHEME")]
        color_scheme: Option<asbuilt_core::ColorScheme>,
        /// Leave out the visitor's System / Light / Dark control and its script.
        #[arg(long)]
        no_scheme_toggle: bool,
        /// Leave out the diagram viewer (Fit, 1:1, Wide, Legend, Fullscreen) and its script.
        #[arg(long)]
        no_viewer: bool,
        /// Draw every curated view as a diff from this revision, in place of the `[[docs.diff]]` entries (needs git).
        #[arg(long, value_name = "REV")]
        diff_from: Option<String>,
    },
    /// Render every view to an SVG (needs Node).
    Render {
        /// The repository root; the current directory by default.
        root: Option<PathBuf>,
        /// Write here instead of `<model dir>/views` (relative to the root).
        #[arg(short, long, value_name = "DIR")]
        output: Option<PathBuf>,
    },
}

#[derive(Subcommand)]
enum ExportFormat {
    /// The computed model as JSON, with the machine-specific link fields removed.
    Json {
        /// The repository root; the current directory by default.
        root: Option<PathBuf>,
        /// Write here instead of `<model dir>/model.json` (relative to the root).
        #[arg(short, long, value_name = "PATH")]
        output: Option<PathBuf>,
    },
}

/// `check --format` and `conform --format`, kept here so the library's `Format` carries no clap.
#[derive(Clone, Copy, clap::ValueEnum)]
enum FormatArg {
    Text,
    Json,
}

impl From<FormatArg> for commands::Format {
    fn from(arg: FormatArg) -> Self {
        match arg {
            FormatArg::Text => commands::Format::Text,
            FormatArg::Json => commands::Format::Json,
        }
    }
}

/// `diff --format`: `check`'s two and the pull request comment.
#[derive(Clone, Copy, clap::ValueEnum)]
enum DiffFormatArg {
    Text,
    Json,
    Markdown,
}

impl From<DiffFormatArg> for asbuilt::diff::Format {
    fn from(arg: DiffFormatArg) -> Self {
        match arg {
            DiffFormatArg::Text => Self::Text,
            DiffFormatArg::Json => Self::Json,
            DiffFormatArg::Markdown => Self::Markdown,
        }
    }
}

fn main() {
    let cli = Cli::parse();
    let config = cli.config.as_deref();
    let result = match &cli.command {
        Command::Survey { root, output } => commands::survey(
            root.as_deref().unwrap_or(".".as_ref()),
            config,
            output.as_deref(),
        ),
        Command::Check { root, format } => commands::check(
            root.as_deref().unwrap_or(".".as_ref()),
            config,
            (*format).into(),
            &mut std::io::stdout().lock(),
            &mut std::io::stderr().lock(),
        ),
        Command::Conform { root, format } => commands::conform(
            root.as_deref().unwrap_or(".".as_ref()),
            config,
            (*format).into(),
            &mut std::io::stdout().lock(),
            &mut std::io::stderr().lock(),
        ),
        Command::Diff {
            range,
            root,
            format,
        } => commands::diff(
            root.as_deref().unwrap_or(".".as_ref()),
            config,
            range,
            (*format).into(),
            &mut std::io::stdout().lock(),
            &mut std::io::stderr().lock(),
        ),
        Command::Validate { root } => commands::validate(
            root.as_deref().unwrap_or(".".as_ref()),
            config,
            &mut std::io::stderr().lock(),
        ),
        Command::Export {
            format: ExportFormat::Json { root, output },
        } => commands::export_json(
            root.as_deref().unwrap_or(".".as_ref()),
            config,
            output.as_deref(),
            &mut std::io::stderr().lock(),
        ),
        Command::Docs {
            root,
            output,
            no_render,
            title,
            source_url,
            home_url,
            home_title,
            stylesheet,
            force,
            color_scheme,
            no_scheme_toggle,
            no_viewer,
            diff_from,
        } => commands::docs(
            root.as_deref().unwrap_or(".".as_ref()),
            &commands::DocsArgs {
                config_path: config,
                output: output.as_deref(),
                no_render: *no_render,
                force: *force,
                title: title.as_deref(),
                source_url: source_url.as_deref(),
                home_url: home_url.as_deref(),
                home_title: home_title.as_deref(),
                stylesheet: stylesheet.as_deref(),
                color_scheme: *color_scheme,
                no_scheme_toggle: *no_scheme_toggle,
                no_viewer: *no_viewer,
                diff_from: diff_from.as_deref(),
            },
            &mut std::io::stderr().lock(),
        ),
        Command::Render { root, output } => commands::render(
            root.as_deref().unwrap_or(".".as_ref()),
            config,
            output.as_deref(),
            &mut std::io::stderr().lock(),
        ),
    };
    match result {
        Ok(code) => std::process::exit(code),
        Err(e) => {
            eprintln!("asbuilt: {e}");
            std::process::exit(EXIT_ERROR);
        }
    }
}
