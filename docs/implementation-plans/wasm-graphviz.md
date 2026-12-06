# Rendering without a system Graphviz - Implementation Plan

**Feature:** `render` and `docs` lay views out with the WebAssembly Graphviz
that LikeC4 already ships, not a system `dot`.

**User Story:** As someone running `asbuilt docs` on my machine or in CI, I
want the diagrams drawn without installing Graphviz, by the same Graphviz
release everywhere, so that a model change cannot fail the build because the
runner's Graphviz is old, and the diagrams I see locally are the ones CI
draws.

**Roadmap:** `roadmap-now-wasm-graphviz` in `crates/site/public/roadmap.json`
(0.5.0; planned for 0.4.0, which shipped the LikeC4 1.60.0 pin and the
action's Graphviz install on Ubuntu 26.04 without it). Its acceptance
criteria are the three unit tests named in slice 1.

## Why

`render` is the one step that needs a system Graphviz: `likec4 gen dot`
writes one `.dot` file per view, and asbuilt runs `dot -Tsvg` on each. 0.3.1
had to teach the action a per-OS install (`action/install-graphviz.sh`)
because Ubuntu's apt ships Graphviz 2.43, whose spline router fails
("triangulation failed") on some layouts. That install covers only Ubuntu
24.04 and 26.04 on amd64 (26.04 added once `ubuntu-latest` moved to it); arm
runners and every machine outside the action still get whatever `dot` is
installed, and layout differs between Graphviz releases.

## Research (2026-10-31)

- LikeC4 1.59.4, the release asbuilt pins, depends on
  `@hpcc-js/wasm-graphviz` at exactly 1.22.2 (Apache-2.0), a WebAssembly
  build of Graphviz 15.0.0. LikeC4 lays out with it by default; its
  `--use-dot` flag switches to a system `dot`. So the package is already in
  the tree every asbuilt user installs.
- LikeC4 1.60.0, pinned since issue #9, depends on `@hpcc-js/wasm-graphviz`
  at exactly 1.29.2, a build of Graphviz 16.1.0, and so do 1.61.0 and
  1.61.1. The next two bullets were measured against 1.22.2 and the one
  after them against 1.29.2.
- LikeC4's CLI has no SVG export (`export png`/`jpg` drive Chromium through
  Playwright), so asbuilt has to call the WebAssembly Graphviz itself.
- A Node script importing the cached package laid out all 10 of this repo's
  views in 81 ms (32 ms of it loading the module), where the system `dot`
  15.1.0 took about a second. It also laid out all 18 of playwright-rust's,
  including `view_playwright_rs_protocol`, the view apt's 2.43 fails on.
- Against the system `dot` 15.1.0, every view had the same nodes and edges,
  and with the numbers stripped the SVGs matched element for element
  (classes, colors, and arrowheads, which the docs legend reads) except that
  a few edge paths had more control points. Canvases differed by at most
  0.6%: the WebAssembly build has no Pango and estimates text widths.
- Rerun against 1.29.2 (2026-12-05): all 10 of this repo's views laid out
  in 0.67 s, npx's startup included. Against the system `dot` 15.1.0,
  every view had the same nodes, edges, classes, and titles, and canvases
  differed by at most 1.4% (`view_asbuilt`, 2440 against 2407 wide).
- `@hpcc-js/wasm-graphviz-cli` (1.11.4) is the wrong tool: its `main()`
  catches every error and exits 0, it takes one file per process and writes
  only to stdout, and a path that does not exist is parsed as DOT text.

## Design

- asbuilt carries a short ES module (`layout.mjs`, beside `likec4.rs`, in
  through `include_str!`) that loads `@hpcc-js/wasm-graphviz` once, lays out
  every `.dot` file in the directory it is given into an SVG beside it, and
  exits 1 after printing the file that failed and Graphviz's message (2
  when the directory or LikeC4 cannot be found).
- `render` writes the module into its scratch directory and runs it through
  the install its other LikeC4 calls use: `npx --yes -p likec4@<pin> node
  <module> <scratch dir> <pin>`. So the layout downloads nothing more, and
  the Graphviz is the pinned LikeC4's own with no second pin to keep in
  step. It passes the directory, not one argument per view, because
  `npx.cmd` runs under `cmd.exe` on Windows, which caps a command line at
  8191 characters.
- A bare `import` resolves from the module's own location, not npx's
  install, and npm names that install in no environment variable. So the
  module looks beside each `PATH` entry (npx puts its `node_modules/.bin`
  first) for `likec4` at the version it was given, and resolves
  `@hpcc-js/wasm-graphviz` from there with `createRequire`, which follows
  the package's `exports`. A project's own `node_modules/.bin` can come
  earlier on `PATH` with another LikeC4, which the version check skips.
- No system-`dot` option. Two render paths would mean two sets of tests and
  output that depends on the machine again, for a gain (Pango's text
  measurement) that the research puts under 1%.
- What goes away: the install steps in `test.yml`, `pages.yml`, and
  `upstream-likec4-check.yml`, `dot_banner` and the old-Graphviz advice with
  their tests, and the `dot_banner` exclude in `.cargo/mutants.toml`.
- What stays: the action's Graphviz step, for a pinned release before
  0.5.0 only. The action's ref and the pin in `asbuilt.toml` move apart
  (Dependabot bumps the ref and not the pin), so a consumer such as
  playwright-rust, which runs `docs` through the action, can reach a
  v0.5.0 action with `asbuilt = "0.4.0"`, and that release still runs
  `dot`. The step, `action/install-graphviz.sh`,
  `action/needs-graphviz.sh`, and their checks come out once no supported
  pin is older than 0.5.0.

## Slices

### Slice 1: `render` through the WebAssembly Graphviz

`render` takes a runner seam (`render_with`), so unit tests in
`crates/asbuilt/src/likec4.rs` drive it with a fake `npx`. The roadmap's
acceptance criteria are three of them:

- `render_lays_out_with_the_pinned_wasm_graphviz`: `render` runs `likec4
  gen dot` and then the layout run through the pinned LikeC4, and nothing
  else.
- `every_view_is_laid_out_in_one_run`: one layout run covers every view.
- `a_view_that_fails_to_lay_out_fails_render_and_is_named`: the layout
  run's failure is `render`'s error, its output unchanged.

The `likec4_` lane backs them with the real calls: `render` with a `dot`
first on `PATH` that leaves a marker if it is ever run, and the module
naming a view Graphviz cannot lay out (exit 1). The two workflows that run
that lane, the LikeC4 job in `test.yml` and the upstream LikeC4 check, drop
their Graphviz install and render this repo's views before the tests.
`dot_banner`, the old-Graphviz advice, their tests, and the
`dot_banner` exclude in `.cargo/mutants.toml` go.

### Slice 2: the action and the remaining workflows

`action/needs-graphviz.sh` takes the resolved version as well as the
command and asks for Graphviz only before 0.5.0, so the action installs it
for an older pin and not from 0.5.0 on. The action job's check of that
script gains version cases, and its 0.2.0 `docs` step keeps exercising the
install. `pages.yml` builds from the checkout and drops its install.

### Slice 3: docs

`CHANGELOG.md` (a Changed entry: Graphviz is no longer needed, and the
output is laid out by Graphviz 16.1.0 everywhere), the README's
requirements (its Installation note, the action section, and the
development list), `skills/asbuilt/SKILL.md` and `references/cli.md`, the
skill version, and the site's copy (the install note in
`components/install.rs`, the features blurb, the `asbuilt.toml` and
`card_likec4.sh` snippets, its README, and `preview.sh`'s requirements).

## Definition of Done

- The three acceptance tests pass and the item's `status` is `done`.
- The `likec4_` lane renders this repo's views and the consumer fixture
  with no `dot` on `PATH`.
- `crates/site/preview.sh` passes (the docs tree is rendered by the new path).
- Once 0.5.0 is tagged, the action job gains a `version: "0.5.0"`,
  `command: docs -o site` step on every runner, followed by a check that
  the Graphviz step installed nothing. Until a 0.5.0 release exists, only
  the version cases of `needs-graphviz.sh` cover the gate, and not the
  action passing it the resolved version.
