<h1 align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="brand/lockup-dark.svg">
    <img src="brand/lockup-light.svg" width="360" alt="asbuilt">
  </picture>
</h1>

<p align="center">
  <a href="https://crates.io/crates/asbuilt"><img src="https://img.shields.io/crates/v/asbuilt.svg" alt="crates.io"></a>
  <a href="https://docs.rs/asbuilt-core"><img src="https://docs.rs/asbuilt-core/badge.svg" alt="docs.rs"></a>
  <a href="https://github.com/padamson/asbuilt/actions?query=branch%3Amain"><img src="https://img.shields.io/github/check-runs/padamson/asbuilt/main?label=CI&amp;logo=github" alt="CI"></a>
  <a href="#license"><img src="https://img.shields.io/crates/l/asbuilt" alt="License: MIT OR Apache-2.0"></a>
  <a href="https://likec4.dev"><img src="https://img.shields.io/badge/dynamic/regex?url=https%3A%2F%2Fraw.githubusercontent.com%2Fpadamson%2Fasbuilt%2Fmain%2Fcrates%2Fasbuilt%2Fsrc%2Flib.rs&amp;search=LIKEC4_VERSION%3A%20%26str%20%3D%20%22(%5B%5E%22%5D%2B)%22&amp;replace=%241&amp;label=LikeC4&amp;color=45ba4b" alt="LikeC4 version pinned by the CLI"></a>
  <img src="https://img.shields.io/badge/MSRV-1.88-555" alt="MSRV 1.88">
  <a href="https://skills.sh/padamson/asbuilt"><img src="https://skills.sh/b/padamson/asbuilt" alt="skills.sh"></a>
</p>

Keep a [LikeC4](https://likec4.dev) architecture model that describes the
code as it is, the way as-built drawings describe a building as
constructed rather than as designed.

`asbuilt survey` reads a code base and writes the `.c4` model: crates as
containers, modules as components, module-to-module references as
relations labeled with the item names they reference, and the metadata
that ties every element to a path in the tree. Nothing in the model is
hand-written and nothing in the code is annotated. `asbuilt check` surveys
again and fails when the committed model no longer matches, so it runs as
a pre-commit hook and as a CI step. `asbuilt conform` holds the same
references to an architecture you declare in `asbuilt.toml`: groups of
crates or modules in layers, where a group may use only the groups below
it. Validation, export, and rendering are
LikeC4's; `asbuilt` shells out to a pinned `npx likec4` for those and
reimplements none of it.

The core is language-agnostic, with one front-end per language. The Rust
front-end (`asbuilt-rust`) ships first. It is implemented in Rust so it
installs as one static binary that a pre-commit hook in any repo can
call, and so later front-ends can use Rust-native parsers without a Node
or Python runtime present.

The landing site is at https://padamson.github.io/asbuilt/, versioned
per release, and every snapshot carries this repo's own architecture
documentation under `architecture/`: `asbuilt docs` over the model that
`asbuilt survey` wrote for this very code base, with the views LikeC4
rendered. The site is built, driven with playwright-rs, and deployed by
`.github/workflows/pages.yml` (`docs/versioned-site.md`).

## Status

0.4.0. The model, the Rust front-end, `survey`, `check`, the LikeC4
wrappers, and `docs` are in use on this repo and on
[playwright-rust](https://github.com/padamson/playwright-rust). 0.4.0
pins LikeC4 1.60.0, whose grammar reserves `sizing`, so a module by
that name is emitted as `sizing_` (re-run `asbuilt survey` after
upgrading if you have one). The action installs Graphviz's own 15.1.1
package on Ubuntu 26.04 as well as 24.04 (amd64); 0.3.1 added it for
24.04, whose apt ships Graphviz 2.43, which fails to lay out some views.
0.3.0 added a release pin in `asbuilt.toml`, a GitHub Action that
installs the pinned release and checks, a `check` that names what
changed (and speaks JSON), and relation kinds you can tell apart, with
a legend in every diagram. Before 1.0 a minor version may change the
model's shape or the CLI, and `CHANGELOG.md` names every such change;
0.3.0 changed every model's `specification` block, so re-run `asbuilt
survey` after upgrading from 0.2.

## Installation

```bash
cargo install asbuilt
cargo binstall asbuilt     # the release's prebuilt binary, no compile
```

Each GitHub release also carries the archives directly: Linux
(static for x86_64 and aarch64, and a glibc x86_64 build), macOS, and
Windows, each with a
build-provenance attestation (`gh attestation verify <archive> --repo
padamson/asbuilt`). To try what is on `main` before it is released, `cargo install --git
https://github.com/padamson/asbuilt asbuilt`.

`survey` and `check` need only cargo. `validate`, `export json`,
`render`, and `docs` shell out to `npx likec4` (Node) at the release
the badge above names; `render` and `docs` lay views out with the
WebAssembly Graphviz that LikeC4 ships, so no Graphviz install is
needed (a release before 0.5.0 runs Graphviz `dot`). `docs --no-render`
reuses SVGs already rendered and needs no Node.

## Usage

```bash
asbuilt survey                 # writes docs/architecture/model.c4
asbuilt check                  # exit 1 with a diff, naming what changed, when the model is stale
asbuilt check --format json    # the same as one JSON object
asbuilt conform                # exit 1 naming each relation that breaks a declared layer; reports module cycles
asbuilt diff main...HEAD       # what changed in the committed model since this branch left main
asbuilt validate               # likec4 validate over the model directory (and curated views beside it)
asbuilt export json            # docs/architecture/model.json, machine-independent
asbuilt render                 # one SVG per view under docs/architecture/views/
asbuilt docs                   # a static HTML tree under docs/architecture/site/, embedding those SVGs
```

Every subcommand takes an optional root (the current directory by
default) and `--config <path>`. Exit codes: 0 done or current, 1 drift,
an invalid model, or a broken rule, 2 anything else, with the file or id
in the message.

### What the model says

One container per crate; one component per module, nested as in the
code; a `tests`, an `examples`, and a `bin` element per crate that has
them (each a kind of its own, so `[theme]` colors them apart); and one
relation per pair of modules, with the referenced item names as the
label and the strongest evidence as the kind (`implements`,
`constructs`, `calls`, `names`, or `uses`), each drawn with its own line
and arrowhead.
Descriptions come from the first paragraph of
each module's `//!` doc. Paths resolve through `pub use` chains and glob
re-exports to the defining module; an edge from a module to its own
ancestor or descendant is never recorded. A path enters another surveyed
crate only under a name the referring crate's manifest gives it: a
`path` dependency on that crate (or one the workspace's `[patch]` points
at it), by its rename if it has one (tests,
benches, and examples see `[dev-dependencies]` too, and every target its
own crate's lib), so a crates.io package named like a member is not that
member. A macro's body counts when it
parses as Rust (`assert_eq!`, `vec!`, `fuzz_target!`); method calls on
values are not resolved.

### Configuration

Optional `asbuilt.toml` at the root:

```toml
asbuilt = "0.4.0"                                   # the release the model is surveyed by

[output]
path = "docs/architecture/model.c4"

[docs]
title = "playwright-rust"
source_url = "https://github.com/padamson/playwright-rust/blob/main/"
home_url = "../"                                    # a link back to the hosting site on every page

[[docs.diff]]                                       # from 0.5.0: a curated view drawn as what changed since a revision
view = "core"
from = "v0.4.0"

[theme]
container = "#f0a884"                               # the diagrams in your palette, per element kind

[rust]
extra_manifests = ["crates/site-e2e/Cargo.toml"]   # crates in the repo but outside the workspace
include_tests = true
include_examples = true

[[externals]]                                       # what a survey of the code cannot find
id = "node_driver"
kind = "process"
title = "Playwright driver"
technology = "Node.js process"

[[externals.relations]]
from = "playwright_rs.server.playwright_server"
title = "spawns"
technology = "stdio"
```

`asbuilt` pins the release: every command run by another one stops
before reading anything else and names the `cargo install` line for the
pinned one, so a contributor with an older or newer binary is not shown
its output as drift. It is a top-level key, so it goes above the first
table. A `from` that names no generated element fails the survey, so a
typo is an error rather than a missing edge. `[docs] title` and `source_url`
name the documentation tree and turn its paths into links;
`home_url`, `home_title`, and `stylesheet` fit it into a host site.
`docs` replaces only the files an earlier run wrote, and refuses to
overwrite tree files it did not write unless `--force`. `[theme]`
colors each element kind in the rendered diagrams, with a light and a
dark color the docs pages switch between; a visitor can pick System,
Light, or Dark in the header, and `[docs] color_scheme` and
`scheme_toggle` set the default or leave the control out. Every
diagram sits in a frame at a readable scale with Fit, 1:1, Wide,
Legend, and Fullscreen controls, zooms with the wheel and Ctrl or ⌘ (or
a pinch) and pans by drag, and carries a legend of the element and
relation kinds it draws; `[docs] viewer = false` (or `--no-viewer`) leaves
the viewer and its script out. Curated views go in
a sibling `.c4` file that references generated ids; `asbuilt validate`
catches a stale one. From 0.5.0, a `[[docs.diff]]` entry draws a curated view a
second time on the Curated views page, as what changed since `from` (a
tag, a branch, or anything else `git rev-parse` takes): both revisions
laid out once, with each element and edge marked added, removed, or
changed, and a toggle that leaves out what was added (Before) or what
was removed (After); `asbuilt docs --diff-from <rev>` draws every curated
view that way from `<rev>`, without an entry. Rendered SVGs and the docs tree are build output:
commit `model.c4` and the curated views, and ignore the rest.

### Architecture rules

From 0.5.0, `[conform]` in `asbuilt.toml` declares the architecture, and
`asbuilt conform` checks a fresh survey against it (an earlier release
rejects `[conform]` as a table it does not read):

```toml
[[conform.architecture]]
name   = "service"
within = "service"                  # its modules; omit for the workspace's crates
layers = ["api", ["logic", "store"], "domain"]   # top first; an array is one layer

[conform.architecture.groups]
api    = ["service.api"]
logic  = ["service.logic"]
store  = ["service.store"]
domain = ["service.domain"]

[[conform.allow]]                   # an exception, with the reason it stays
architecture = "service"
from   = "service.store.legacy"
to     = "service.logic"
reason = "the v1 import path; removed with the v1 API"
```

A group may use only groups in lower layers, and groups sharing a layer
may not use each other. A member holds everything under it, so a new
module joins its parent's group, while a new crate (or a new module
under `within`) fails until it is placed. A violation names the edge,
both groups, and the items behind it, and `conform` prints a
`[[conform.allow]]` entry to paste for each one, with an empty reason
that fails until someone writes it. An entry matches by prefix, so one
written for an edge to a crate covers that crate's modules too. An exception that excuses nothing
fails too, so fixing the code retires it. `--format json` gives the
same as one object.

Over crates (no `within`), what each `Cargo.toml` declares counts too. A
`[dependencies]` or `[build-dependencies]` entry on another crate that
breaks a layer fails before any code uses it, and a group can be held to
a list of external crates, so a domain stays free of I/O, async
runtimes, and frameworks:

```toml
[conform.architecture.externals]   # below the [[conform.architecture]] whose groups it names
domain = ["thiserror"]             # [] allows none; a group with no entry is not checked
```

A listed crate that no member declares fails the run, as a stale
exception does. `[dev-dependencies]` never count, and only direct
dependencies do: a crate that pulls in `tokio` through another
dependency is not seen.

`conform` also reports each cycle among sibling modules: modules that
reach one another through calls, constructions, or `impl`s (types that
only name each other do not count). It needs no architecture for that,
only a `[conform]` table, which may be empty. With no `[conform]` table,
or with one that declares no architecture and turns the cycle check off,
it stops with an error, so a run that checked nothing cannot pass. A
cycle is a warning unless you raise it, and an exception names the
cycle's members:

```toml
[conform]
cycles = "error"                    # "warn" (the default) reports and passes; "off" skips it

[[conform.cycle_allow]]
members = ["svc.orders", "svc.billing"]
reason  = "billing settles an order, and an order prices through billing"
```

A layer rule is checked on each relation on its own, and catches what
the model records: named types, calls, constructions, `impl`s, and `use`s. A value reached
through a method chain whose type is never named makes no edge, and
neither does anything in `std`. `check` and `conform` are separate: a
broken rule does not fail `check`, and `conform` does not read the
committed model.

### Keeping it honest

```yaml
# .pre-commit-config.yaml (pre-commit or prek)
repos:
  - repo: https://github.com/padamson/asbuilt
    rev: v0.4.0
    hooks:
      - id: asbuilt-check
      - id: asbuilt-conform     # 0.5.0 and later, with a [conform] table in asbuilt.toml
```

The hooks run the `asbuilt` on the PATH, so install the release `rev`
names; with the release pinned in `asbuilt.toml`, any other one stops
with the install line instead of reporting drift. It runs when a `.rs`
file, a `Cargo.toml`, `asbuilt.toml`, or anything under
`docs/architecture/` changes; a model kept elsewhere (`[output] path`)
sets `files:` on the hook to include its directory. `asbuilt-conform`
runs on the same files less `docs/architecture/`.

In CI, one step:

```yaml
- uses: padamson/asbuilt@v0.4.0
```

The action reads the release from the pin in `asbuilt.toml` (or its
`version` input), installs that release's archive only once `gh
attestation verify` says asbuilt's release workflow built it from that
tag (a release with no archive for the runner is built with `cargo
install` instead, and the run says so), and runs `asbuilt check`.
`command:` runs any other subcommand instead (`docs -o site` writes the
documentation tree), installing Graphviz for `render` and `docs` only
for a release before 0.5.0, which still runs `dot`; `command: ''`
installs only. A newer release is a notice in the run, never a failure. Run it
on every platform the code builds on: the survey is byte-identical
across them.

From 0.5.0, the action can post what changed in the architecture as a
comment on a pull request, and keep that one comment current as the
pull request moves:

```yaml
# .github/workflows/architecture.yml
on: pull_request
permissions:
  contents: read
  pull-requests: write
jobs:
  diff:
    runs-on: ubuntu-latest
    concurrency:
      group: asbuilt-diff-${{ github.event.pull_request.number }}
      cancel-in-progress: true
    steps:
      - uses: actions/checkout@v5
        with:
          fetch-depth: 0
          persist-credentials: false
      - uses: padamson/asbuilt@v0.4.0
        with:
          command: diff origin/${{ github.base_ref }}...${{ github.event.pull_request.head.sha }} --format markdown
          comment: true
```

`comment: true` writes the command's output to the job summary and posts
it on the pull request, or edits the comment it posted before; there is
one such comment per pull request, so a second step with `comment: true`
edits the first one's. Give it a job of its own, outside any matrix:
legs running side by side would each post one. A pull request that changes no element or
relation gets no comment, and one posted earlier is edited to say so. A
fork's pull request gets a read-only token, so there the diff is in the
job summary only, and the step still passes. The concurrency group stops
a slower run for an earlier push from overwriting a newer diff. The
comment ends with the `asbuilt docs --diff-from` command that draws each
curated view as the pull request's diff, to run with its head checked
out.

## Brand

The asbuilt mark (a telescope sighting over a graduated arc) and the
AS/BUILT wordmark live in [`brand/`](brand/), with the fonts they need
and a `VERSION` a copy records. A site that links to asbuilt can copy
the directory whole; its README says how each piece is used.

## Agent skill

```bash
npx skills add padamson/asbuilt
```

Works with [Claude Code](https://claude.ai/code),
[Codex](https://openai.com/codex/), [Cursor](https://cursor.com), and any
other [compatible agent](https://agentskills.io/clients). The install copies
the skill into your repo and records its source in `skills-lock.json`.

## Development

See [CLAUDE.md](CLAUDE.md) for development commands.

### Prerequisites

- [Rust toolchain](https://rustup.rs/) (MSRV: 1.88)
- [prek](https://github.com/j178/prek) for pre-commit hooks: `cargo install prek && prek install`
- Node (for `npx likec4`), only for the tests and commands that
  validate or render a model

### Build and test

```bash
cargo build --workspace
cargo nextest run --workspace
```

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE) or
  <http://www.apache.org/licenses/LICENSE-2.0>)
- MIT license ([LICENSE-MIT](LICENSE-MIT) or
  <http://opensource.org/licenses/MIT>)

at your option.
