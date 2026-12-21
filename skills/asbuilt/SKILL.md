---
name: asbuilt
description: Use when a repo has an `asbuilt.toml` or a `docs/architecture/model.c4`, when `asbuilt check` or `asbuilt conform` fails in a pre-commit hook or CI, or when asked to draw, update, or explain a code base's architecture with LikeC4. Covers survey, check, diff between two revisions, conform and its architecture rules, externals and theme config, curated views, the documentation tree, and what the model does and does not record.
license: MIT OR Apache-2.0
metadata:
  version: "0.13.2"
---

# asbuilt

`asbuilt` keeps a [LikeC4](https://likec4.dev) architecture model that
describes the code as it is, the way as-built drawings describe a
building as constructed rather than as designed. `asbuilt survey` reads
the code base and writes the `.c4` model; `asbuilt check` surveys again
and exits 1 with a diff, naming what changed, when the committed model
no longer matches.
Nothing in the model is hand-written and nothing in the code is
annotated, so the model cannot drift from the code without `check`
saying so.

## When to use

- The repo has an `asbuilt.toml` at its root, or a committed
  `docs/architecture/model.c4`.
- A pre-commit hook or CI step running `asbuilt check` or `asbuilt
  conform` is red.
- You are asked to draw, update, or explain the architecture of a Rust
  code base.

## The three rules

1. **Never edit `model.c4`.** It is generated. Run `asbuilt survey` and
   commit the result; that is the whole fix for a red `check`. A
   command that stops on the pin (exit 2, `pins asbuilt X.Y.Z, but this
   is asbuilt ...`) needs the pinned release installed, with the
   `cargo install` line it prints; never move the pin to match whatever
   is on the PATH.
2. **Curated views go in a sibling file** (`docs/architecture/views.c4`,
   say) that references generated ids. `asbuilt validate` runs LikeC4's
   parser over the directory and rejects a stale id, which is the gate
   for hand-written views.
3. **Externals go in `asbuilt.toml`, not in the code.** Nothing static
   says a module spawns a Node process; `[[externals]]` does, and a
   `from` that names no generated element is an error, not a missing
   edge.

## What the model records

- One **container** per crate (id is its lib target's name, else the
  package name with `-` as `_`; title the package name; technology
  `library crate`, `proc-macro crate`, `library and binary crate`,
  `proc-macro and binary crate`, `binary crate`, `test crate`,
  `example crate`, or `crate` for a package with none of those
  targets), one **component** per module nested in the real hierarchy,
  plus, each an element kind of its own and tagged the same, one
  `tests` and one `examples` element per crate that has them and a
  `bin` per bin other than the crate's own (with no lib, the bin named
  after the package is the crate), so `[theme]` colors them apart from
  modules.
- Every surveyed element carries `metadata { path }` and, unless it is
  the surveyed root itself, a `link` relative to the model file (an
  external has neither), and the first paragraph of the module's `//!` doc as
  its description. A crate's description comes from its lib's root
  (`lib.rs`), or with no lib from the bin named after the package; a
  crate with neither has none. In a crate with a lib and a bin, write
  the `lib.rs` paragraph about the whole crate: each bin has its own
  component.
- One **relation** per (source module, target module) pair, kind the
  strongest evidence found (`implements` > `constructs` > `calls` >
  `names` > `uses`), label the referenced item names, sorted. Each
  kind is drawn its own way: solid lines for `implements` (hollow
  triangle), `constructs` (diamond at the constructed end), and `calls`
  (chevron), dotted for `names` (filled dot) and `uses` (hollow dot). A
  filled triangle marks an edge merging relations of several kinds; its
  line is theirs when they share one, dashed when they do not. Paths
  resolve through `pub use` chains and glob re-exports to the defining
  module. Where a module shares its name with a function defined,
  imported by name, or brought in by a glob beside it, a call lands on
  the function and a path through the name (`x::thing()`) on the
  module. A `use` of that name relates to both, except a private one
  that a path in its module goes through, which leaves the choice to
  that path; `x::{self}` names the module alone. An edge between a
  module and its own ancestor or
  descendant is never recorded: `mod x;` is structure, not coupling. A path enters
  another surveyed crate only through a `path` dependency the referring
  crate declares (or one the workspace's `[patch]` points at it), under
  the name it gives it (tests, benches, and
  examples see `[dev-dependencies]` too; every target sees its
  own crate's lib), so a registry crate named like a member draws no edge
  to the member.
- Generated views: `index` (containers and externals) and one scoped
  view per element with children, named `view_<id with _ for .>`.

## What it does not record

A macro's body counts only when it parses as Rust (comma-separated
expressions, statements, or items), so `assert_eq!`, both forms of
`vec!`, and `fuzz_target!` contribute their references, while a body in
another syntax (Leptos `view!`, a `quote!` with `#var` interpolations)
records only the macro's own path. Method calls on values are not
resolved (`conn.send()` records nothing), and `#[cfg(test)]` items are
skipped. A module that reaches another only through those is missing
its edge; the fix is in asbuilt, not in a hand-written overlay.

## Architecture rules

`asbuilt conform` (0.5.0 and later) holds the code to an architecture
declared under `[conform]` in `asbuilt.toml`; an earlier release rejects
the table, so check `asbuilt --version` and the pin before adding one.
The table declares groups of crates or modules in layers, where a group
may use only the groups below it. `conform` exits 1 on a
relation that points up (or between groups sharing a layer), naming the
edge, its groups, and the items behind it, and on a crate or module in
no group. Between crates, a dependency `Cargo.toml` declares counts as
an edge too, and a group of crates can be held to a list of external
crates (`[conform.architecture.externals]`). A red `conform` is fixed in
the code, or by moving the member to the group it belongs in, or by a
`[[conform.allow]]` with a `reason` someone can defend; `conform` prints
one to paste for each violation, with an empty `reason` that fails until
it is written. An external crate off its list is fixed by removing the
dependency or by adding it to the list, which is the same kind of
decision as an exception. Never write a reason you do not know, nor add
a crate to a list nobody approved; ask. `check` and `conform` are separate gates:
the model can match the code while the code breaks the architecture.

`conform` also reports each cycle among sibling modules (calls,
constructions, and `impl`s; names alone do not count), with or without
an architecture: a warning by default, a failure under `cycles =
"error"`. It needs a `[conform]` table, which may be empty; without one,
or with no architecture and `cycles = "off"` (nothing to check),
it exits 2, so do not read that as a broken tool. A cycle is fixed by moving the piece one module needs from the
other below both, or kept with a `[[conform.cycle_allow]]` naming its
members and a `reason`; as with an exception, ask before writing a
reason you do not know.

## Commands

`survey`, `check`, and `conform` need only cargo. `diff main...HEAD`
(0.5.0 and later) needs only git: it reads the committed model at both
revisions and names what changed between them as `check` names drift,
exiting 0 whatever changed. `validate`, `export json`,
`render`, and `docs` shell out to `npx likec4` at the release the CLI pins,
or to the package `[likec4]` in `asbuilt.toml` names in its place.
From 0.5.0, `render` and `docs` lay views out with the WebAssembly
Graphviz LikeC4 ships and need nothing else; an earlier release also
needs Graphviz `dot`. `docs --no-render` reuses rendered SVGs and needs
neither. `asbuilt docs` writes a static HTML tree
(index, one page per crate with its modules and relations, the
diagrams embedded) that serves from any directory; mount it under a
docs site or Pages, with `[docs] home_url` for a link back to the host
and `[docs] stylesheet` for its palette. `docs` replaces only the files
an earlier run wrote and refuses, before rendering, to overwrite tree
files it did not write unless `--force`. `[theme]` colors each element
kind in the rendered diagrams, and the docs pages inline the views and
switch them between the light and dark colors with the page, which a
visitor can pin to System, Light, or Dark. Rendered SVGs and the docs tree are
build output: commit `model.c4` and curated `.c4` files, and ignore
`views/` and the tree. Details, exit codes, and the `asbuilt.toml` keys:

- [`references/cli.md`](references/cli.md): every subcommand and its exit codes.
- [`references/config.md`](references/config.md): `asbuilt.toml`.
- [`references/model-ids.md`](references/model-ids.md): how ids are spelled, for curated views.
