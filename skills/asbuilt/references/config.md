# asbuilt.toml

Optional, at the repository root. Every key has a default; an unknown key
inside `[output]`, `[docs]`, `[rust]`, `[conform]`, `[likec4]`, an `[[externals]]`
entry, or a `[theme]` color table is an error naming the file, and so is a
top-level entry asbuilt does not read (`[rsut]`, `[[external]]` for
`[[externals]]`, or a key such as `title` outside `[docs]`).

```toml
# The release this config and its model are written for. Every command
# run by another release stops before checking the rest of the file, naming
# both releases and the `cargo install asbuilt --version X.Y.Z --locked`
# line; absent, any release runs. Exact: a patch can change survey output.
# A top-level key, so above the first table: written below one, TOML puts
# it in that table, which rejects it.
asbuilt = "0.5.0"

[output]
# Where `survey` writes and `check` reads, relative to the root.
path = "docs/architecture/model.c4"

[docs]
# The title of the documentation tree `asbuilt docs` writes; the root
# directory's name when absent.
title = "playwright-rust"
# Turns every element's path into a link. Absent: paths are plain text.
source_url = "https://github.com/padamson/playwright-rust/blob/main/"
# A link back to the site that hosts the tree, first in every page's
# header trail (home / tree title). Relative values resolve from each page's depth, so
# "../" is the directory above the tree under any mount point.
home_url = "../"
# The text of that link; the URL itself when absent. Every page's <title>
# starts with it: "playwright-rust · Architecture · xtask".
home_title = "playwright-rust"
# A stylesheet linked last on every page, resolved like home_url. It can
# restate the page tokens (--bg, --fg, --muted, --accent, --rule, --frame
# for the header and footer rules, --code, --figure-bg) and the diagram
# variables (--c4-*) in the host's palette.
stylesheet = "../architecture.css"
# The scheme pages show before a visitor chooses: "system" (the default),
# "light", or "dark".
color_scheme = "system"
# A System / Light / Dark control in every page's header, and theme.js
# behind it. Set false to leave it out.
scheme_toggle = true
# The diagram viewer on every inlined view (a frame at a readable scale;
# zoom and pan; Fit, 1:1, Wide, Legend, Fullscreen) and viewer.js behind it. Set false to leave
# it out; with both false the tree has no script.
viewer = true

# A curated view drawn again on the Curated views page, after its own
# drawing, as what changed since an earlier revision: the committed model
# at `from` and the current one laid out once, each element and edge
# marked added, removed, changed, or unchanged, with a toggle (in the
# viewer) that leaves out what was added (Before) or what was removed
# (After).
# `view` is a view a curated .c4 file beside the model declares; `from`
# is anything `git rev-parse` takes, so CI checks out the history it
# names. One entry per drawing; an entry naming any other view, or a
# revision Git cannot resolve, fails `docs`. `render` does not draw it:
# `docs --no-render` reuses the drawing an earlier `docs` run left.
# `docs --diff-from <rev>` draws every curated view from `<rev>` in place
# of these entries. From 0.5.0; an earlier release rejects the key.
[[docs.diff]]
view = "core"
from = "v0.4.0"

[theme]
# A color per element kind: `container`, `component`, `bin`, `tests`,
# `examples`, or an external's `kind`. A kind with no entry keeps LikeC4's default blue. `light` is
# what `render` draws the SVG files with; the docs pages switch to
# `dark` under a dark scheme (the light color again when absent).
component = { light = "#ffffff", dark = "#3d2c22" }
container = { light = "#ce422b", dark = "#8f2d19" }
process = "#e9d4c8"

[likec4]
# A LikeC4 to run in place of the release asbuilt pins, for validate,
# export, render, and docs, such as a build of a LikeC4 change not yet
# released: what `npx -p` installs (a tarball's URL or path, or
# likec4@version), a package named `likec4`. A path starting with `.` is
# relative to this file's directory. npx can reuse an install for a spec
# it has seen, so give each build its own file name. Every run that uses
# it says so on stderr. Absent, the pin runs.
package = "https://github.com/you/likec4/releases/download/v1.61.1-fork.1/likec4-1.61.1-fork.1.tgz"
# Required: the version that package reports, which the layout run looks for.
version = "1.61.1-fork.1"

[rust]
# Crates inside the repo but outside the workspace, each with its own
# lockfile. Relative to the root.
extra_manifests = ["crates/site/Cargo.toml", "crates/site-e2e/Cargo.toml"]
# One `tests` element per crate (its own kind) for its test and bench targets.
include_tests = true
# One `examples` element per crate (its own kind) for its example targets.
include_examples = true

[[externals]]
id = "node_driver"            # a LikeC4 identifier as written (letters, digits, _; no leading digit, no keyword); must not collide with a generated id
kind = "process"              # the LikeC4 element kind; not one the survey generates (container, component, bin, tests, examples)
title = "Playwright driver"
technology = "Node.js process"
description = "The official Playwright server, assembled by build.rs."

[[externals.relations]]
from = "playwright_rs.server.playwright_server"   # a generated element id, or another external's id
title = "spawns"
technology = "stdio"
```

`from` may be written the way the model spells the id or the way LikeC4
will (`-` as `_`). A `from` that names nothing fails the survey with the
external and the `from` in the message; a wrong module name is a
generator error, not a diagram that quietly omits an edge.

`[theme]` colors are declared in the generated specification, so a
theme change changes `model.c4`: re-survey and commit, and `check`
reports drift until you do. A key naming a kind the model does not have
fails the survey with the kinds it does have; a color that is not
`#rrggbb`, a table without `light`, or an unknown key in the table fails
the config with the key or value named.

## Architecture rules

`[conform]` declares the architecture `asbuilt conform` holds the code
to, and how a cycle among modules counts. Nothing else reads it: the emitted model is the same with it and
without it. Both arrive in 0.5.0; an earlier release rejects `[conform]`
as a top-level table it does not read, so pin 0.5.0 or later first.

```toml
[[conform.architecture]]
name   = "core"                     # named by exceptions and in each violation
within = "my_core"                  # its children are the members; omit for the surveyed crates
layers = [["front", "drift"], "derive", "data", "base"]   # top first; an array is one layer
exempt = ["my_core.util"]           # members the rules leave out

[conform.architecture.groups]
front  = ["my_core.frontend"]
drift  = ["my_core.check", "my_core.read"]
derive = ["my_core.emit", "my_core.theme"]
data   = ["my_core.config", "my_core.model"]
base   = ["my_core.error"]

[[conform.allow]]
architecture = "core"               # the architecture whose rule this excuses
from   = "my_core.model.legacy"     # by prefix: the element and everything under it
to     = "my_core.emit"
reason = "the v1 import path; removed with the v1 API"
```

A group may use only groups in lower layers, and groups listed together
in one layer may not use each other; members of one group may use each
other. Each group and `exempt` entry names a member, and a member
stands for itself and everything under it, so a new module joins its
parent's group with no config change (`a.b` holds `a.b.c`, not `a.bc`). Ids are written as the model spells them or as
LikeC4 does (`-` as `_`).

The scope is every surveyed crate (`extra_manifests` included) without
`within`, or the children of the element `within` names. Every member
of the scope must be in a group or under `exempt`, so a new crate (or a
new module, under `within`) fails `conform` until it is placed, and so
does a group or `exempt` entry that names no element. A `tests` or
`examples` element is in no scope: it needs no group, and a relation
from one is never a violation. Edges to `[[externals]]` are not
checked. An `exempt` member is not checked either, and a path through
it is not followed: rules apply to each relation on its own.

Without `within`, where the members are crates, a `[dependencies]` or
`[build-dependencies]` entry on another surveyed crate (on any platform)
is an edge as well, so a wrong-way dependency fails `conform` before any
code uses it. A relation between the same two crates that breaks the
rule carries a `[dependencies]` entry as a second piece of evidence
instead; the entry is a violation of its own only when no relation backs
it. A `[build-dependencies]` entry is always a violation of its own,
since the survey does not read build scripts, so an exception for a
relation does not cover it. A `[dev-dependencies]` entry is never an
edge, and a `[dependencies]` entry counts even when only the crate's
tests use it, so keep test-only dependencies under
`[dev-dependencies]`. Only direct dependencies count: a crate that pulls
in `tokio` through another dependency is not seen.

A group of crates can be held to a list of external crates (any package
that is not a surveyed crate), under the architecture whose groups it
names:

```toml
[[conform.architecture]]
name   = "service"
layers = ["api", ["application", "persistence"], "domain"]

[conform.architecture.groups]
api         = ["svc_api"]
application = ["svc_application"]
persistence = ["svc_persistence"]
domain      = ["svc_domain"]

[conform.architecture.externals]
domain = ["thiserror"]              # [] allows none; a group with no entry is not checked
```

A member that declares an external crate its group's list leaves out
is a violation naming the crate, the package, and the table. Any crate
the survey does not cover counts as external, a `path` dependency
included: surveying one member of a larger workspace leaves its sibling
crates out, so list them or survey from the workspace root. Packages
are compared as `Cargo.toml` names them (the package, not a `rename`),
with `-` and `_` taken as the same, as crates.io takes them. A listed
package that no member of the group declares fails the run, as a stale
exception does, so removing a dependency retires its entry. TOML
attaches `[conform.architecture.externals]` to the
`[[conform.architecture]]` above it, so keep it under that table.

Exit 2 (the config cannot be checked) for the following. The ones that
need no model (layers against groups, names, `externals`, and
exceptions) are checked
whenever `asbuilt.toml` is read, so they fail `survey` and `check` as
well: a group `layers` names but
`groups` does not declare, a group in no layer or in two, an id in two
groups (or in a group and `exempt`) or under another entry's member, an
entry that is not a member (a module of a crate, without `within`; a
grandchild of `within`; a `tests` element), a `within` naming no element, two
architectures with one `name`, an `externals` table in an architecture
with `within` (its members are modules, which declare no dependencies),
and an `externals` entry for a group `groups` does not declare.

`[[conform.allow]]` is a top-level array, so an entry pasted anywhere in
the file belongs to the architecture it names. It suppresses that
architecture's violations whose ends are under its `from` and `to`, and
`conform` lists each edge it excused on every run. An exception that
excuses nothing fails the run, so fixing the code retires it. An empty
`reason`, or an `architecture` the file does not declare, is exit 2.
When `conform` finds violations it prints an entry for each with `reason
= ""`, ready to paste; it never edits `asbuilt.toml` itself.

With only a `[conform]` table, which may be empty, `conform` also
reports each cycle among sibling modules (children of one element): modules that reach one another
through `implements`, `constructs`, and `calls` relations, a relation
between modules under two siblings counting for the siblings. A cycle of
named types or `use`s alone is not reported (two modules whose types name
each other are common in a data model), and crates are not checked, since
Cargo refuses a cycle among them. `cycles` under `[conform]` says what a
cycle does to the run:

```toml
[conform]
cycles = "warn"                     # the default: reported, and the run passes
                                    # "error" fails the run; "off" skips the check

[[conform.cycle_allow]]
members = ["svc.orders", "svc.billing"]
reason  = "billing settles an order, and an order prices through billing"
```

A `[[conform.cycle_allow]]` entry excuses the cycle whose members are
exactly the ones it lists, in either spelling and any order, so a module
that joins the cycle brings it back. `conform` lists the relations each
entry excused on every run, so a new call between the members shows. One that excuses nothing fails the
run whatever `cycles` says (under `"off"` none is checked): update its
members if the cycle gained or lost a module, and remove it if the cycle
is gone. An empty
`reason`, or fewer than two distinct members, is exit 2. A bin that
declares the lib's modules again (`mod a;` in both `lib.rs` and
`main.rs`) compiles them twice, and the model holds both copies, so one
cycle in those files is two findings (`app.a, app.b` and `app.app.a,
app.app.b`), each with its own `cycle_allow`; fixing the cycle clears
both. A `[conform]` table with no architecture, an empty one included,
runs the cycle check alone. With no `[conform]` table, or no
`asbuilt.toml` at the root, `conform` exits 2 and names the file it
looked for, so a run from the wrong root cannot pass unnoticed. A
`[conform]` with no architecture and `cycles = "off"` leaves nothing to
check, and is exit 2 as well.
