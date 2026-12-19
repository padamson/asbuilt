# asbuilt command line

Every subcommand takes an optional `[root]` (the repository root, the
current directory by default) and the global `--config <path>` to read a
config from somewhere other than `<root>/asbuilt.toml`.

| Command | Does | Needs |
|---|---|---|
| `asbuilt survey [root] [-o PATH]` | writes the model at the configured path, or at `-o` (relative to the root); creates parent directories; prints nothing on success | cargo |
| `asbuilt check [root] [--format text\|json]` | surveys in memory and compares with the committed model; when current, prints `<model> is current`; on drift, prints the unified diff on stdout and on stderr what changed (`+ module app.store`, `- app.client -[calls]-> app.server`, `~ crate app: description`) then the verdict; `--format json` (the default is `text`) puts all of it in one object on stdout (see "check's JSON") | cargo |
| `asbuilt conform [root] [--format text\|json]` (0.5.0 and later) | surveys in memory and checks the code against each architecture under `[conform]` in `asbuilt.toml`, and looks for cycles among sibling modules (see "What `conform` reports"); reads no committed model, so a stale one is `check`'s to report | cargo |
| `asbuilt diff <range> [root] [--format text\|json\|markdown]` (0.5.0 and later) | names each element and relation added, removed, or changed in the committed model between two revisions, reading the model from Git at the path the working tree's config names: `<a>..<b>` compares the two commits, `<a>...<b>` the merge base of the two with `<b>`, and an empty side is `HEAD`; prints `<model>: N changes in <range> (<from>..<to>)`, with the short SHAs it compared, then a line per change as `check` writes them (in place of the count, `no change` for the same model at both, and `no element or relation changed` with `; only the specification or views did` after the SHAs when only those did); a revision with no model reads as one with nothing in it; for a model asbuilt did not write, prints the unified diff on stdout and says so on stderr; `--format json` puts all of it in one object on stdout (see "diff's JSON"), and `--format markdown` writes a comment for a pull request (see "diff's Markdown"); exits 0 whatever changed | git |
| `asbuilt validate [root]` | `likec4 validate` over the model directory, which also checks curated `.c4` files beside the model | Node |
| `asbuilt export json [root] [-o PATH]` | `likec4 export json`, normalized (the machine-specific `links[].relative` removed), to `<model dir>/model.json` by default | Node |
| `asbuilt render [root] [-o DIR]` | `likec4 gen dot`, then every view laid out in one Node process by the WebAssembly Graphviz LikeC4 ships (before 0.5.0, `dot -Tsvg`), one SVG per view with its `.dot` beside it, and `.asbuilt-edges.json` (the relations each view's edges draw, from `likec4 export json`), into `<model dir>/views` by default; a view Graphviz cannot lay out fails the run, naming it; see "What `render` replaces" | Node (and Graphviz before 0.5.0) |
| `asbuilt docs [root] [-o DIR] [--no-render] [--force] [--title TEXT] [--source-url URL] [--home-url URL] [--home-title TEXT] [--stylesheet URL] [--color-scheme SCHEME] [--no-scheme-toggle] [--no-viewer] [--diff-from REV]` | a static HTML tree (index, one page per crate with modules and relations, the views inlined) into `<model dir>/site` by default; renders first unless `--no-render`; exits 1 on a stale model; `--diff-from` (0.5.0 and later) draws every curated view as a diff from `REV`, in place of the `[[docs.diff]]` entries; see "What `docs` writes" | Node (and Graphviz before 0.5.0); neither with `--no-render`; git for a `[[docs.diff]]` or `--diff-from` |
| `asbuilt --version` | the version, with the build commit when not a tagged release | |

## check's JSON

`asbuilt check --format json` writes one object on stdout and nothing on
stderr unless it fails (exit 2, the error as text). The exit code is the
same as without the flag.

```json
{
  "model": "docs/architecture/model.c4",
  "current": false,
  "readable": true,
  "changes": [
    {"change": "added", "element": {"id": "app.store", "kind": "component", "noun": "module"}},
    {"change": "removed", "relation": {"from": "app.client", "to": "app.server", "kind": "calls"}},
    {"change": "changed", "element": {"id": "app", "kind": "container", "noun": "crate"},
     "fields": ["description"], "kind_was": null},
    {"change": "changed", "relation": {"from": "a", "to": "b", "kind": "constructs"},
     "fields": ["kind", "label"], "kind_was": "calls",
     "names": {"gained": ["New"], "lost": ["old"]}}
  ],
  "diff": "--- a/docs/architecture/model.c4\n+++ b/docs/architecture/model.c4\n…"
}
```

Read the verdict from `current` (or the exit code), never from
`changes`: drift no element or relation explains (a blank line, a
reordered label) is `current: false` with `changes: []`. `readable`
false means the committed model is not one this release wrote: `changes`
is `null` and the diff is all there is; `diff` is `null` when current.

Every change has `change` (`added`, `removed`, `changed`) and either an
`element` (`id`, `kind`, and `noun`, the surveyed language's word for
the kind) or a `relation` (`from`, `to`, `kind`: the fresh kind, or the
committed one when removed). A changed one lists the `fields` that
changed (an element's `kind`, `title`, `description`, `technology`,
`path`, `tags`; a relation's `kind`, `label`, `technology`) and
`kind_was`, the committed kind when `kind` is among them, else `null`. A
changed relation's `names` are those its label `gained` and `lost`;
both are empty when it was only reordered or a name repeated. Ids are as
the `.c4` file writes them.

## diff's JSON

`asbuilt diff <range> --format json` (0.5.0 and later) writes one object
on stdout and nothing on stderr unless it fails (exit 2, the error as
text). It exits 0 whatever changed, as without the flag.

```json
{
  "model": "docs/architecture/model.c4",
  "from": {"rev": "main", "commit": "4e8009d6c1f0b2a3e5d7c9b8a6f4e2d0c1b3a5f7"},
  "to": {"rev": "HEAD", "commit": "9a1c3e5b7d0f2a4c6e8b1d3f5a7c9e0b2d4f6a8c"},
  "changed": true,
  "readable": true,
  "changes": [
    {"change": "added", "element": {"id": "app.store", "kind": "component", "noun": "module"}}
  ],
  "diff": "--- a/docs/architecture/model.c4\n+++ b/docs/architecture/model.c4\n…"
}
```

`rev` is each end of the range as typed (`HEAD` for an empty side), and
`commit` the full SHA it resolved to; for `<a>...<b>`, `from.commit` is
the merge base, not `<a>`. `changed` says whether the model's text
differs between the two: `false` gives `diff: null`, and a change to the
specification or views alone gives `true` with `changes: []`.
`readable`, `changes`, and `diff` are `check`'s (see "check's JSON"),
with the model at `from` in place of the committed one and the model at
`to` in place of the fresh survey. Unlike `check`'s, `readable` can be
false with `changed` false: the same model at both, not one this release
wrote, gives `changes: null`, and one it did write gives `changes: []`.
A revision with no model reads as one with nothing in it.

## diff's Markdown

`asbuilt diff <range> --format markdown` (0.5.0 and later) writes a
comment for a pull request on stdout, and nothing on stderr unless it
fails. `<base>...<head>` is the range for one: it compares from where
the branch left its base.

````markdown
<!-- asbuilt-diff -->
**`docs/architecture/model.c4`: 3 changes in `4e8009d..d6c3cf0`**

```diff
+ module app.store
- e2e.tests -[calls]-> app.client
~ app.client -> app.server: + PORT
```

To draw it, check out `d6c3cf06d5ff65fbbbfeb519368bac6aaa67bc4b` and run `asbuilt docs --diff-from 4e8009df175dcf98b83429db48f1e2a0ca829318 -o asbuilt-diff` at the top of the repository: each curated view is drawn as this diff on `asbuilt-diff/views.html`.
````

The lines are the text format's, elements before relations, and within
each added, then removed, then changed. After 50 the rest sit in a
`<details>` block. Lines that would take the comment past GitHub's limit
are left out, and a line after the list says how many changes are not
shown. The last line gives the `docs --diff-from` command that draws the
diff, with the full SHA of the earlier commit compared (for
`<base>...<head>`, the merge base), to run at the top of the repository
with the later one checked out. A root below the top is named in the
command and in the page's path, and a later commit with no model gets no
command. In
these lines and the text format's, a backslash, a control character, a
line separator, and a bidirectional override are written as escapes
(`\\`, `\n`, `\u{2028}`, `\u{202e}`), so each change stays on its own line
and reads in order.

The first line is always `<!-- asbuilt-diff -->`, so whatever posts the
comment can find the one it posted before and edit it. When no element or
relation changed (the same model at both, or only its specification or
views differ), the second line is `<!-- asbuilt-diff: no change -->` and
there is no list: post nothing for that unless there is a comment to
update. A model this release did not write gets a comment saying so,
without the patch.

## What `conform` reports

`conform` checks each relation the survey finds against the layers of
each declared architecture (`[[conform.architecture]]`, in
[config.md](config.md)). A relation from a group to one in a higher
layer, or between two groups listed in one layer, is a violation. Each
relation is checked on its own: a path through an `exempt` member, or
through any other group, is not followed. `conform` catches the
references the model records (a named type, a call, a construction, an
`impl`, a `use`) and not a value reached through a method chain whose
type is never named, nor anything in `std`. Where the members are crates
it also reads what each `Cargo.toml` declares: a dependency on another
surveyed crate is an edge, and an external crate off its group's
`externals` list is a violation.

As text, each violation is a block on stdout:

```
service.logic (logic) -> service.api (api)
  breaks layers in service: logic is below api
  calls handle
```

A violation between crates lists each manifest entry behind it by its
`Cargo.toml` table (`[dependencies] svc_api`,
`[target.'cfg(unix)'.build-dependencies] gen`): a `[dependencies]` entry
under the relation it backs, and an entry no relation backs (every
build dependency among them) in a violation of its own between the two
crates.
An external crate off its group's list is a block of its own, with no
paste-ready entry (the list is where the decision goes):

```
svc_domain (domain) -> tokio
  breaks externals in service: tokio is not on domain's list
  [dependencies] tokio
```

then a line for each element in no group, each group or `exempt` entry
that names no element, each `externals` entry no member declares, and
each exception that excused nothing; then the
edges each exception excused (also on a clean run, so a new edge under
an exception's prefixes shows); then, under a `# To accept, paste and
give each a reason` line, a `[[conform.allow]]` entry per violation with
`reason = ""`. Each kind comes in that order across every architecture.
An entry matches by prefix, so one printed for an edge to a crate covers
the edges to its modules as well. The verdict goes to stderr: `asbuilt: 1 violation of service`,
counting violations, mapping problems, and stale exceptions together.
With nothing wrong, stdout is `<root dir> conforms to <architectures>`
(after any excused edges) and stderr is empty. With a `[conform]` that
declares no architecture, the line is `<root dir> declares no
architecture; checked for cycles among modules only`.

Each cycle among sibling modules (`cycles` in [config.md](config.md)) is
a block after the violations, mapping problems, and excused edges, and
ahead of the paste-ready `[[conform.allow]]` entries. It lists its
members and then every relation between two of them, which is every edge
of the cycle:

```
cycle among svc.billing, svc.orders
  svc.billing -> svc.orders: calls settle
  svc.orders -> svc.billing: calls price
```

then a line for each `cycle_allow` that excused nothing (no cycle has
exactly its members: update them if the cycle grew or shrank, remove the
entry if the cycle is gone), and for each one that excused its cycle,
with the relations it excused under it (also on a clean run). The
paste-ready entries end the output: the `[[conform.allow]]` ones, then,
under a `# To accept a cycle, paste and give it a reason` line, a
`[[conform.cycle_allow]]` entry per cycle with `reason = ""`. A relation line lists every item the model records for
that relation (the model merges the references between two elements into
one relation, under its strongest kind), so not every item is of the
kind the line names. Under `cycles = "warn"` (the default) a run with no
other problem passes, and stderr says `asbuilt: warning: 1 cycle among
modules`, ahead of the verdict when something else fails the run. Under
`"error"` each cycle fails the run and the verdict counts
it (`asbuilt: 1 violation of service, 1 cycle`), and a stale
`cycle_allow` fails the run under either (`1 cycle exception that
excuses nothing`).

`--format json` writes one object on stdout:

```json
{
  "conforms": false,
  "architectures": [
    {
      "name": "service",
      "conforms": false,
      "violations": [
        {"rule": "layers", "breach": "upward",
         "from": "service.logic", "to": "service.api",
         "from_group": "logic", "to_group": "api",
         "evidence": [{"source": "relation", "kind": "calls", "items": ["handle"]}]},
        {"rule": "externals", "from": "svc_domain", "from_group": "domain",
         "package": "tokio",
         "evidence": [{"source": "manifest", "table": "dependencies",
                       "package": "tokio", "platform": null}]}
      ],
      "mapping": {
        "unplaced": [{"id": "service.cache", "kind": "component", "noun": "module"}],
        "names_nothing": [{"group": "api", "entry": "service.old"}],
        "unused_externals": [{"group": "domain", "package": "thiserror"}]
      },
      "exceptions": [
        {"from": "service.store", "to": "service.api", "reason": "the v1 path",
         "stale": false, "excused": [{"rule": "layers", "…": "a violation, as above"}]}
      ]
    }
  ],
  "cycles": "warn",
  "findings": [
    {"finding": "cycle", "severity": "warn",
     "members": ["svc.billing", "svc.orders"],
     "relations": [
       {"from": "svc.billing", "to": "svc.orders", "kind": "calls", "items": ["settle"]},
       {"from": "svc.orders", "to": "svc.billing", "kind": "calls", "items": ["price"]}
     ]}
  ],
  "cycle_exceptions": [
    {"members": ["svc.api", "svc.auth"], "reason": "the login redirect", "stale": false,
     "relations": [{"from": "svc.api", "to": "svc.auth", "…": "as in a finding"}]}
  ]
}
```

A violation's `rule` is `layers` or `externals`. A `layers` violation
has a `breach`, `upward` (to a higher layer) or `same_layer`, and both
ends with their groups; an `externals` one has the declaring crate, its
group, and the `package`. Each `evidence` entry is a `relation`, with
its strongest `kind` and the `items` that make it, or a `manifest`
entry, with its `table` (`dependencies` or `build-dependencies`), the
`package` as its own manifest names it, and the `platform` its
`[target.'...']` table names (`null` for none). Layer violations come
first, then external ones. `mapping.unplaced` lists a member
of the scope in no group (not its children again), with the language's
noun for its kind; `names_nothing` lists a group entry (`group` is
`null` for `exempt`) that names no element; `unused_externals` lists an
`externals` entry that no member of its group declares. An exception is `stale`
when `excused` is empty, and a stale one fails the run. Ids are as the
`.c4` file writes them.

`cycles` is the setting the run used: `warn`, `error`, or `off`, so an
empty `findings` under `off` is not read as "no cycles".
`findings` lists each cycle no `cycle_allow` excused, sorted by its
`members`, with the `severity` `cycles` gave it (`warn` or `error`) and
each relation between two members as `from`, `to`, its `kind`, and its
`items`. `cycle_exceptions` lists each `cycle_allow`, with the
`relations` of the cycle it excused, and `stale` (with no relations)
when it excused none. Both are empty under `cycles = "off"`, and
`architectures` is empty when the config declares none.

## What `render` replaces

`render` writes into a scratch directory inside the output directory and
touches nothing else until every view has rendered. Then it removes the
views an earlier render made that the model no longer has (a `.dot`
LikeC4 wrote, recognizable by its `likec4_viewId` attribute, and the
`.svg` beside it), moves the new files in, and removes the scratch
directory. `.asbuilt-edges.json` is the render's own and is replaced
with them. A failed render (no Node, or a view Graphviz cannot lay
out) leaves the previous SVGs in place, and files no render made, such
as a logo in a shared asset directory, are never touched.

## What `docs` writes

The tree uses these names, and `docs` treats them as its own:
`index.html`, `views.html` (only when there are curated views),
`style.css` (the page), `theme.css` (the diagrams), `theme.js` (the
scheme control, unless `--no-scheme-toggle`), `viewer.css` and
`viewer.js` (the diagram viewer, unless `--no-viewer`),
`containers/<id>.html`,
and `views/<view>.svg` copied from the render. The header draws the
asbuilt mark before the tree's title, in the page's `--accent`. Every page carries
`<meta name="generator" content="asbuilt docs X.Y.Z">` and a `<footer>`
naming the same release ("Built with asbuilt vX.Y.Z", with the build
commit when it is not a tagged release); `docs` recognizes a tree as its
own by the meta's `asbuilt docs` prefix, so a tree any release wrote is
replaced without `--force`. Every link but the footer's is relative, so
the tree serves from any directory. This layout, the
classes, and the variables below are stable within 0.x; a change to any
of them is called out in the changelog.

A view LikeC4 drew (its `.dot` carries `likec4_viewId`) is inlined as
`<svg class="c4" data-view="<view>">`, each node and group box classed
`c4-k-<kind>` by element kind, a node's secondary text `c4-muted`, an
edge label's backing `c4-label-bg`. A node whose element the page knows
carries a `<title>` with its id (the hover tooltip) and is wrapped in
an `<a>` to where the element is documented: a crate's page, a module's
section on it, an external's row on the index; the page's own crate is
named but not linked. An edge whose endpoints the page knows carries
`data-from` and `data-to` (their ids), a `<title>` naming them, and an
invisible `c4-hit` twin of its line to click; with the viewer, a figure
carries `<script type="application/json" class="viewer-edges">` mapping
each `from->to` to the relations the edge draws (endpoint ids and
links, kind, items, technology): those the render's
`.asbuilt-edges.json` names for the edge, so a view that filters
relations out lists only what it keeps. The record carries a
fingerprint of each view's `.dot`; where the `.dot` has changed since,
or the record says nothing of a view or an edge (a render by a release
before 0.5.0 writes none), the edge lists every relation between its
ends. A record `docs` cannot read is a warning, with the same result. Any other SVG is an `<img>`.
`theme.css` colors the inlined views from `[theme]`: per kind,
`--c4-<kind>-fill`, `-stroke`, `-text`, and `-muted`, for light and for
dark; group boxes are a tint of their kind's color over `--bg`, and
edges and labels follow `--fg`, `--bg`, and `--muted` (`--c4-edge`,
`--c4-edge-text`, `--c4-label-bg`), and how strongly a group box takes
its kind's color is `--c4-group-fill-mix` and `--c4-group-stroke-mix`.
A host stylesheet can restate any of these.

Each `[[docs.diff]]` entry adds a `<section class="view-diff">` to
`views.html` after its view's figure, headed `<view> since <from>`. Its
drawing is a render of one model: the committed model plus every element
and relation only the model at `from` has, written into a scratch
directory beside copies of everything else LikeC4 reads in the model
directory (each `.c4`, `.likec4`, and `.like-c4` file at any depth,
and its project config; what the config's `include` paths or image
aliases name outside the model directory is not copied, and a view
drawn from it comes out missing). It is rendered into `views/diff/<key>/` beside the other views,
where the key is a fingerprint of those files, so `--no-render` reuses a
drawing only while the two models and the curated files are the same,
and names one it cannot find; a run that renders removes the drawings
no entry uses any more. Under `--no-render`, an entry whose view the
page draws no curated figure for is named on stderr and left out. Each node, group box, and edge
is classed `asbuilt-added`, `asbuilt-removed`, `asbuilt-changed`, or
`asbuilt-unchanged` (an edge by the relations it draws, changed when
they differ), and its `<title>` adds the line `diff` prints for each
change. Its ids are prefixed `<view>-since-<n>`, counting the entries
from 1, and its figure has no popover. Its `<figure>` carries
`data-diff-state="changes"`, and `theme.css` styles the marks only
under that attribute: it outlines an addition in `--accent`, fades and
dashes a removal, draws a change heavier, and subdues the rest. With
the viewer, a toggle above the controls (Before, Changes, After) sets
the attribute to `before`, which hides what was added, or `after`,
which hides what was removed, each drawn without the marks; every node
stays where the one layout put it, and a changed element shows its
later title and description throughout. The toggle ships hidden, so
without the script the figure shows the changes. A host page that
embeds the figure keeps its attribute. `docs --diff-from <rev>` (0.5.0
and later) draws such a section for every curated view, from `<rev>` as
typed, in place of the entries, and says so on stderr when there is no
curated view to draw. `docs` runs `git` only for these entries and
`--diff-from`.

Every inlined view sits in a frame the viewer sizes: at the scale that
fits the text column, held between 0.7 and 1, so a wide view scrolls
inside its frame (at most three quarters of the window tall) instead
of shrinking its text, and a small one is not blown up. The wheel with
Ctrl or Cmd held (what a trackpad pinch sends) zooms about the pointer,
the + and − buttons step, and + − 0 work from the keyboard with the
frame focused; a plain wheel scrolls the page as usual, and dragging
pans a view larger than its frame (the grab cursor says so; a view
that fits offers neither; a drag that starts on a node pans without
following its link). A click on an edge opens the relations it stands
for, one line each with both endpoints linked: the whole list behind
an edge LikeC4 labels `[...]`, or every item of one it truncates.
Escape, the close button, or a click elsewhere dismisses it. The bar's hint names the modifier for the platform (⌘ on a Mac,
Ctrl elsewhere) and is left out on a touch-only device. The other
controls: Fit (the whole view at any scale), 1:1 (as
LikeC4 laid it out), Wide (every figure on the site takes the window's
width, kept in `localStorage` under `asbuilt-docs-wide`), Legend, and
Fullscreen. Every diagram carries a legend of what it draws: each
element kind, by the surveyed language's word with a swatch in its
color, and each relation kind its edges stand for, with a sample of
its line and head (a filled triangle is an edge merging several kinds:
"several strong kinds" on a solid line, "several weak kinds" on a
dotted one, "several kinds" dashed), read off the drawing itself, so a filtered
view lists only what it shows. The viewer makes it the frame's last
strip, inside its border, and Legend hides every figure's, kept under
`asbuilt-docs-legend`; without the viewer it is a row under the
diagram. Its styles are in `theme.css`, so an embedded figure has them. The controls
ship hidden and the script reveals them, so without JavaScript a view
is scaled to the column as before. `--no-viewer` (or `[docs] viewer =
false`) leaves the viewer, its stylesheet, and its script out. A host
page can embed one of the tree's figures (the `<figure data-viewer>`
from a page, its links re-based) with the page tokens defined and
`theme.css`, `viewer.css`, and `viewer.js` loaded; the script also sets up a
figure added after the page loads.

The pages follow the system's light or dark setting. With the scheme
control (the default), a visitor can pick System, Light, or Dark in the
header; the choice is kept in `localStorage` under
`asbuilt-docs-scheme` for the whole site, and applied before the first
paint. The control ships hidden and the script reveals it, so without
JavaScript a page follows the system setting and shows no dead control.
`--color-scheme light` or `dark` (or `[docs] color_scheme`) sets the
scheme before a visitor chooses, written on the root as `data-theme`,
so it holds without the script too; `--no-scheme-toggle` (or `[docs]
scheme_toggle = false`) leaves the control and the script out.

Before writing, `docs` removes the files under those names that an
earlier run wrote, so a renamed crate's page or a dropped view cannot
ship; anything else in the directory (a `.gitkeep`, a host's own pages)
stays. When one of those names exists and no earlier run wrote it (the
`index.html` is missing or lacks the generator meta), `docs` exits 2
before rendering, and `--force` replaces them. The files are removed
only once the render and the pages are ready, so a failed render keeps
the previous tree. Writing into the model directory itself is allowed:
its `views/` is the render's own and is left alone.

`--home-url` and `--stylesheet` (or `[docs] home_url` and `stylesheet`)
resolve from each page's depth when relative, so `../` names the
directory above the tree from every page.

## Exit codes

- `0`: done, or the model is current, or `diff` reported (whatever
  changed).
- `1`: `check` found drift (the unified diff alone on stdout, so it
  pipes as a patch; on stderr a heading, `<model>: N changes` with a
  line per change, or `no element or relation changed; see the diff`,
  or for a committed model this release did not write `not a model this
  release wrote; see the diff`, and then the verdict), `docs` refused
  because the committed model is stale, or
  `validate` found the model directory invalid (LikeC4's diagnostics on
  stderr), or `conform` found a violation, an element in no group, an
  entry naming nothing, a stale exception or cycle exception, or a cycle
  under `cycles = "error"`.
- `2`: anything else: `asbuilt.toml` pinning another release (checked
  before anything runs), no model yet, no `Cargo.toml` at the root, a
  config typo, an externals `from` or a `[theme]` key naming nothing, a
  bin named like a module, `npx` missing (or, before 0.5.0, `dot`),
  `docs` refusing tree files it did not write, a `[[docs.diff]]` naming
  a view the render did not draw from a curated file (not checked under
  `--no-render`), a revision Git cannot resolve, a model at that
  revision asbuilt did not write or cannot draw with the current one, or
  a model outside the root, `conform` with no `[conform]` table, no
  `asbuilt.toml` at the root, or a `[conform]` that leaves nothing to
  check (no architecture and `cycles = "off"`), `diff` given an argument
  that is not a range, a revision Git cannot resolve, two revisions with
  no merge base for `...`, no model at either revision, or a model
  path outside the root, or `conform` with an architecture it cannot check (a group in no layer or two,
  an id in two groups or under another group's member, an entry that is
  not a member of the scope, a `within` naming nothing, an exception with an empty
  `reason` or naming an undeclared architecture, a `cycle_allow` with an
  empty `reason` or fewer than two distinct members). The message names the file, id, or directory.

## The pre-commit hook and the CI action

```yaml
# .pre-commit-config.yaml (pre-commit or prek)
repos:
  - repo: https://github.com/padamson/asbuilt
    rev: v0.4.0
    hooks:
      - id: asbuilt-check
      - id: asbuilt-conform     # 0.5.0 and later, with a [conform] table in asbuilt.toml
```

The hooks are defined in asbuilt's `.pre-commit-hooks.yaml` and run the
`asbuilt` on the PATH (`language: system`), so install the release `rev`
names. Pin that release in `asbuilt.toml` (`asbuilt = "X.Y.Z"`) and a
contributor on any other one gets the install line instead of a diff;
the CI action reads the same line, so one edit moves both. Without a pin, a stale model reported right after an upgrade is
the binary and the committed model disagreeing about the new release's
output, fixed by `asbuilt survey`. `asbuilt-check` runs when a `.rs` file, a `Cargo.toml`,
`asbuilt.toml`, or anything under `docs/architecture/` changes; a model
kept elsewhere (`[output] path`) overrides `files:` on the hook:

```yaml
      - id: asbuilt-check
        files: (\.rs$|Cargo\.toml$|asbuilt\.toml$|^arch/)
```

`asbuilt-conform` (0.5.0 and later) runs on the same files less the
model directory, since it reads only the code and the config.

In CI, the action installs the pinned release and runs `asbuilt check`:

```yaml
- uses: padamson/asbuilt@v0.4.0
  # with:
  #   version: "X.Y.Z"            # instead of the pin in asbuilt.toml
  #   working-directory: path     # where asbuilt.toml is and the command runs
  #   command: validate           # another subcommand; "" installs only
  #   comment: true               # post the output on the pull request
```

It installs the release archive for the runner only after `gh
attestation verify` confirms asbuilt's release workflow built it from
that release's tag (on Linux, the static musl build where the release
has one); with no archive for the platform it runs `cargo install`,
saying so, and checks no attestation. A newer release on
crates.io is a notice, never a failure. Run it on every platform the
code builds on, which proves the survey byte-identical across them. It
runs one command per step, so `validate` (needs Node) is a second step
with `command: validate`, not a replacement for `check`, and so is
`conform`, with `command: conform`. From 0.5.0, `render` and `docs`
need no Graphviz and the action installs none. For an earlier release's
`render`, and `docs` without `--no-render`, it installs Graphviz when
`dot` is missing: Graphviz's own package, pinned by checksum, on Ubuntu
24.04 and 26.04 (amd64); apt on other Linux runners, with a warning,
since Ubuntu 24.04's 2.43 fails to lay out some views; brew on macOS;
choco on Windows. A `dot` already on the runner is kept. When `dot`
fails and `dot -V` names a release before 3.0, an asbuilt release
before 0.5.0 says so in the error.

With `comment: true` (0.5.0 and later), the action writes the command's
output to the job summary and, on a pull request, posts it as a comment
or edits the one it posted before, found by its first line and by
`github-actions[bot]` as its author. That is one comment per pull
request: a second step with `comment: true` edits the first one's, and
legs of a matrix running side by side would each post one, so give it a
job of its own. The
command is `diff ... --format markdown`; other output fails the step.
The job needs `pull-requests: write`, `fetch-depth: 0` on the checkout
so both revisions are there (and `persist-credentials: false`, so the
token stays out of the checkout's git config), and a concurrency group
per pull request so a slower run for an earlier push cannot overwrite a
newer diff:

```yaml
diff:
  runs-on: ubuntu-latest
  permissions:
    contents: read
    pull-requests: write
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

A diff that names no element or relation posts nothing, and edits a
comment posted before to say so. A token that may not write (a fork's
pull request, or a job without the permission) leaves the job summary
with a notice and does not fail; any other refusal, a rate limit among
them, fails the step.

## Installing

```bash
cargo install asbuilt                                             # from crates.io
cargo binstall asbuilt                                            # the release's prebuilt binary
cargo install --git https://github.com/padamson/asbuilt asbuilt   # from main
```
