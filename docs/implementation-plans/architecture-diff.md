# Architecture diff between revisions - Implementation Plan

**Feature:** `asbuilt diff <a>..<b>` names the elements and relations
added, removed, or changed between two revisions, as text, JSON, or the
Markdown the action posts on a pull request; and `asbuilt docs` draws a
curated view as a diff from an earlier revision, with a toggle between
the two revisions and the changes.

**User Story:** As a reviewer of a pull request in a repo that keeps an
asbuilt model, I want to read and see how the architecture changed (a
module added, a relation that now runs the other way, a crate that gained
a dependency) without reading the `model.c4` diff, so that an
architectural change is seen and discussed in review rather than found
later.

**Roadmap:** two 0.5.0 Now items in `crates/site/public/roadmap.json`:
`roadmap-now-diff` (slices 1 to 3) and `roadmap-now-compare-view`
(slices 4 and 5). Their acceptance criteria are the tests named in the
slices below.

**Approach:** Vertical slicing with outside-in TDD.

**Status:** Accepted. Slices 1 to 4 are done, the comment proven on
#36 (posted, then updated by a second push). Slice 5 lands in three
commits: the drawn diff and its toggle are done, and `docs --diff-from`
with the comment's last line is next.

---

## Why

`check` already says what changed between the committed model and a fresh
survey (`asbuilt_core::check::summarize`), but only as a gate on the
working tree. A reviewer has the `model.c4` diff in the pull request, and
that diff is in the model file's terms (a relation's label rewritten, a
line moved), not the architecture's. The roadmap item asks for the change
between any two commits, named the way `check` names it.

## Research (2026-12-14)

- **The core already does the comparison.** `check::summarize(committed,
  fresh)` reads two `.c4` texts back (`read::read`) and returns every
  `Change`: elements and relations added, removed, or changed, with the
  fields, kinds, and item names that changed. It returns `None` when
  either text is not a model asbuilt wrote, and `check --format json`
  reports that as `"readable": false` with the unified diff. Nothing new
  is needed in `asbuilt-core`.
- **`check`'s output is the contract to match.** Its text summary
  (`summary` and `describe` in `crates/asbuilt/src/commands.rs`) writes
  one line per change (`+ module asbuilt.diff`, `~ asbuilt.commands ->
  asbuilt.git: + show`), and its JSON's `changes` array is built by
  `change_json`. `diff` reuses both rather than adding a second
  vocabulary.
- **LikeC4 1.61 has its own model diff** (the `diff` block, applied by
  `applyModelDiff`, drawn by `computeCompareViews` in `as-is`, `changes`,
  and `to-be` modes). It describes a planned change layered on a model,
  and it cannot carry all of what `Change` does: its `modify` adds only
  tags, links, and metadata to an element, so a changed title,
  description, or relation label has no form there, and a relation is
  removed by its id, which asbuilt's relations do not carry. Its compare
  views are drawn only by LikeC4's own app (the language services behind
  `likec4 start` call `computeCompareViews`), not by `gen dot`, which is
  what `render` uses. The idea they carry is the one to borrow: both
  revisions laid out once, so nodes keep their places between states.
- **A read-back model is enough to draw from.** `Written` keeps each
  element's id, kind, title, description, technology, path, and tags, and
  each relation's kind and label, which is everything `emit` needs to
  write the model block and its views (the label split back into items;
  an external's free-text title may split wrongly, which changes only
  the label drawn).
- **`render` already says which relations each drawn edge stands for.**
  LikeC4 rolls the relations between two modules up into one edge between
  their crates in a crate-level view; `render` records each view's edges
  and the relations behind them in `views/.asbuilt-edges.json` for the
  edge popovers. An edge's change is read from that record, so a
  relation added deep inside a crate marks the edge it rolls up into.

## Decisions

Each has the recommended answer first, which the slices assume.

1. **Evidence: the committed model at each revision.** `diff` reads the
   model file at `<a>` and at `<b>` (`git show <rev>:<path>`) and compares
   the two texts with `summarize`. It needs no checkout, no build, and no
   `cargo metadata` at either revision, and `check` (in the hook and in
   CI) keeps the committed model honest on the branches a reviewer
   compares. The alternative is to survey each revision (a `git archive`
   into a scratch directory, then `survey_model`): it also works for
   revisions before a repo adopted asbuilt, and it compares both sides
   with one asbuilt release, so a release that changed how the model is
   written cannot show up as a change. It costs a full survey of each
   revision, and the survey's `cargo metadata --offline` fails at a
   revision whose dependencies are not in the local Cargo cache.
2. **`git` is run as a process, by the CLI.** It is on every machine
   that has a repo to diff, and the core stays free of processes. A
   pure-Rust Git crate would add a large tree for three calls (`rev-parse
   --verify`, `merge-base`, `show`).
3. **Ranges as `git diff` reads them.** `<a>..<b>` compares the two
   commits, and `<a>...<b>` compares the merge base of the two with `<b>`
   (the pull request form: changes `main` gained since the branch left it
   are not shown as reverted). Each revision is anything `git rev-parse`
   takes. A single revision against the working tree waits for someone
   to ask.
4. **The model path is the working tree's.** `diff` reads `asbuilt.toml`
   where it runs and takes the model's path from it, the same as `check`,
   and looks for that path at both revisions. A model that moved between
   the two reads as missing at one of them.
5. **A model missing at one revision reads as empty there**, so the
   pull request that adopts asbuilt reports every element and relation as
   added. Missing at both is an error naming the path and both revisions,
   and so is a revision Git cannot resolve (exit 2).
6. **Exit 0 whether or not anything changed**, 2 on an error. `diff` is a
   report; `check` and `conform` are the gates. An `--exit-code` flag
   waits for someone to ask.
7. **JSON: `check`'s change objects under a revision header.**
   `{"model", "from": {"rev", "commit"}, "to": {"rev", "commit"},
   "changed", "readable", "changes", "diff"}`. `changed` says whether the
   two texts differ (the verdict, as `current` is for `check`; a change
   to the specification or views alone gives `"changed": true` with an
   empty `changes`), `readable` and `diff` mean what they mean in
   `check`, and each entry in `changes` is what `changes::json` writes.
   `commit` is the full SHA, `rev` what the user typed.
8. **The action posts one comment and keeps it current.** The Markdown
   starts with a hidden marker (`<!-- asbuilt-diff -->`); a new action
   input, `comment: true`, posts the command's output on the pull request
   through `gh` with `github.token`, or edits the comment that already
   carries the marker, and always writes it to the job summary. The
   caller grants `pull-requests: write`. A pull request from a fork gets
   a read-only token, so there the step writes the job summary only and
   says why, without failing. The marker is the same for every model, so
   there is one comment per pull request. A diff with no change edits an existing
   comment to say so and posts none when there is none; the action tells
   by a second marker line (`<!-- asbuilt-diff: no change -->`), which the
   Markdown carries as its second line when it names no element or
   relation; the action reads that line, not the whole body, since a
   name in the list could hold the same text. The comment holds
   no drawing: it ends with the command that draws one (decision 11).
9. **A drawn diff is a curated view.** A `[[docs.diff]]` entry in
   `asbuilt.toml` names a view in the curated `.c4` files beside the
   model and a `from` revision (`view = "core"`, `from = "v0.4.0"`).
   `docs` draws that view from `from` to the model it documents, in its
   own section on the Curated views page, titled with the view and the
   revision, after the view's plain drawing. The section has a three-way
   toggle: Before, Changes (the default, and what the page shows without
   its script), and After. It is drawn in the same frame, with the same
   styles, theme, and zoom as every other view in the tree. An entry that
   names a view no curated file declares, or a revision Git cannot
   resolve, fails `docs` and names it.
10. **One layout of a combined model.** The documented model plus every
    element and relation only the `from` model has, rebuilt as a `Model`
    and written by `emit` into a scratch directory beside a copy of the
    curated files, then laid out once by `render`, so the curated view's
    `include` rules pick its elements as they do for the plain drawing.
    The marks are classes the SVG rewrite adds from the change list
    (`asbuilt-added`, `-removed`, `-changed`, `-unchanged`), and an edge's
    comes from the relations it draws (added or removed when all of them
    are, changed when any is added, removed, or changed). Nothing new goes
    into the `.c4` text or its specification. Each state is CSS over
    those classes: Before hides what is added, After hides what is
    removed, and Changes shows both, with what is unchanged subdued, an
    addition in the accent color with a solid line, a removal faded with a
    dashed one, and a change drawn heavier. Each mark's tooltip says what
    changed, in the text format's words.
11. **The pull request comment gives the command, not the drawing.**
    `docs --diff-from <rev>` draws every curated view as a diff from
    `<rev>`, in place of the `[[docs.diff]]` entries, for a look that is
    not published. The comment's last line is that command with the merge
    base's SHA (`asbuilt docs --diff-from <sha> -o <dir>`, run at the pull
    request's head), and where it writes the Curated views page. Nothing
    is uploaded or hosted.
12. **This repo's example is `core` since `v0.4.0`.** Its `asbuilt.toml`
    gains `[[docs.diff]] view = "core"`, `from = "v0.4.0"`, which draws
    `asbuilt-core` gaining `conform`. `pages.yml` fetches the tag, and the
    `site_architecture_` browser tests, which the Pages job runs against
    the built tree, drive the toggle. `emit.rs` and `read.rs` have changed
    by 18 lines since `v0.4.0`, so slice 5 first checks that the tag's
    model reads and that nothing but the code's changes is marked; if not,
    it picks the earliest tag that holds.

## Design

- `crates/asbuilt/src/git.rs`: the three Git calls, each returning a
  typed error that names the revision or path (`CliError::Revision`,
  `CliError::NoModelAtEither`). `show` returns `None` for a path missing
  at a commit Git resolved, so decision 5 is a branch in `diff`, not a
  string match on Git's stderr.
- `crates/asbuilt/src/diff.rs`: the range parse (a pure function over the
  argument, unit tested), and the text, JSON, and Markdown renderings of
  one comparison with the two revisions, pure over owned values. The JSON
  object for one change (`json`) is in `changes.rs`, where both commands
  use it, and its line (`line`) in `asbuilt_core::check`, where the docs
  tree's tooltips use it too.
- `commands::diff` is the shell: load the config, resolve the range, read
  both texts, `summarize`, render. Text goes on stdout (it is the whole
  output, unlike `check`'s, whose stdout is the patch); an unreadable
  model writes the unified diff of the two texts on stdout and the note
  `check` writes on stderr.
- The acceptance tests run the built binary against a Git repository the
  test builds in a `TempDir` (`git init`, two commits of a fixture
  `model.c4`, signing and hooks off, the author from the environment), a
  new helper in `tests/common/mod.rs`. Fixture texts are written by
  `emit`, so `read` accepts them.
- `crates/asbuilt-core/src/combine.rs`, for the drawing, pure like the
  rest of the core: the combined `Model` from two `Written` models, and
  the mark of each element by id and of each drawn edge from the
  relations it stands for. It joins a group under `[conform]` in
  `asbuilt.toml` in the same change.
- A view's `svg::ViewSource` carries the marks, and `svg::inline` adds
  each node's and edge's class and tooltip; `viewer.css` gains the three
  states, and `viewer.js` the toggle on a frame whose view carries marks.
  A view without marks is drawn as the docs tree draws it today.
- `asbuilt_core::config` reads `[[docs.diff]]`, and `docs::generate` takes
  the diff views' SVGs and marks and puts each in its section on the
  Curated views page.
- `commands::docs` reads the `from` model through `git.rs`, writes the
  combined model and the curated files into a scratch directory, renders
  it there, and reads the edge record, beside the render it already does.
  With `--no-render`, it reuses the SVGs a previous run left, as for the
  plain views.

## Slices

### Slice 1: `diff <a>..<b>` as text

The walking skeleton: the subcommand, the Git calls, the range forms, and
the text rendering.

- `diff_names_what_changed_between_two_revisions` (roadmap): a module
  added, a relation removed, and a relation that gained an item between
  two commits, each named on its line, exit 0.
- `diff_between_revisions_with_one_architecture_reports_no_change`
  (roadmap): two commits whose models are identical (the second changes
  only a source file) report no change, exit 0.
- `diff_with_three_dots_compares_from_the_merge_base`: a change made on
  `main` after the branch point is not reported.
- `diff_reads_a_model_missing_at_one_revision_as_empty` and
  `diff_fails_when_the_model_is_missing_at_both` (exit 2, both revisions
  named).
- `diff_fails_on_a_revision_git_cannot_resolve` (exit 2, the revision
  named).
- Unit tests in `diff.rs` for the range parse (`a..b`, `a...b`, an empty
  side, no dots).

Docs: `CHANGELOG.md` (Added), the README's command list,
`skills/asbuilt/references/cli.md` with a `metadata.version` bump, the
`CLAUDE.md` CLI crate line (the CLI now runs `git`), and `model.c4` for
the new modules and the `git` external.

### Slice 2: `--format json`

- `diff_json_names_changes_as_check_json_does` (roadmap): for one pair of
  models, `diff`'s `changes` equals `check --format json`'s on a working
  tree with the same pair, entry for entry.
- `diff_json_reports_an_unreadable_model_with_the_diff`: a hand-edited
  model gives `"readable": false`, `"changes": null`, and the diff.

Docs: the JSON shape in `cli.md` beside `check`'s, and the skill version.

### Slice 3: `--format markdown` and the pull request comment

- `diff_markdown_is_the_pull_request_comment` (roadmap): the output
  starts with the marker, names the range by short SHA, counts the
  changes, and lists elements, then relations, by change. Past 50 changes
  the rest sit in a `<details>` block, and lines past 60,000 bytes, or
  past what is left of GitHub's 65,536 after a long heading, are left out
  with a line saying how many changes are not shown.
- `diff --format` takes its own enum (`text`, `json`, `markdown`), so
  `check` and `conform` do not accept a `markdown` they cannot write.
- The action's `comment` input, which hands the command's output to
  `action/comment.sh`, and a `pull_request` job in `test.yml` that runs
  that script on this repo's own pull requests with the output of an
  `asbuilt` built from the checkout (`diff origin/<base>...<head>
  --format markdown`, after a `fetch-depth: 0` checkout), since no
  release has `diff` yet. `action/test-comment.sh` holds the script's
  decisions against a fake `gh`. The job skips Dependabot's pull
  requests, since `permissions:` would give that run a token that can
  write in a job that builds the dependencies it bumps. It is the only
  proof of the posting, so the item is not done until it has posted on a
  pull request here and updated that comment on a second push. Once 0.5.0 is tagged, the job runs the action itself
  (`uses: ./`, `version: "0.5.0"`, `comment: true`), which proves the
  input's wiring.
- `/security-review` on this slice: it adds a token with write access to
  the action.

Docs: `CHANGELOG.md` (Added), the README's action section with the
workflow to copy, the site's copy where it lists the commands, and the
skill.

### Slice 4: the combined model and its marks

All pure, in the core, with unit tests against two `Written` fixtures.

- `each_element_and_relation_is_drawn_once_with_its_change` (roadmap,
  `combine.rs`): an element only in the earlier model, one only in the
  later, one changed, and one unchanged are each in the combined model
  once, with that mark, and so are the relations.
- `an_edge_takes_its_mark_from_the_relations_it_draws` (roadmap,
  `svg.rs`): an edge drawing one added and one unchanged relation is
  marked changed, and one drawing only added relations is marked added.
- `a_marked_node_s_tooltip_names_what_changed` (roadmap, `svg.rs`): the
  tooltip carries the text format's line for that change.
- A view with no marks is inlined exactly as `docs` inlines it today.

### Slice 5: the curated diff, its toggle, and the command

- `likec4_docs_draws_a_declared_diff_on_the_curated_views_page` (roadmap,
  `crates/asbuilt/tests/likec4.rs`, the `likec4_` lane): in a fixture
  repository with two commits, a `[[docs.diff]]` entry puts a marked
  drawing of that view, and only that view, on the Curated views page.
- `docs_fails_on_a_diff_of_a_view_no_curated_file_declares` (`cli.rs`).
- In `crates/site-e2e/tests/architecture.rs`, on this repo's `core`
  since `v0.4.0`:
  - `site_architecture_diff_toggle_hides_what_each_revision_lacks`
    (roadmap): Before hides every added element and After every removed
    one.
  - `site_architecture_diff_toggle_keeps_every_node_in_place` (roadmap):
    each element left keeps its bounding box.
  - `site_architecture_diff_subdues_what_is_unchanged_only_on_the_changes`:
    the marks style only the Changes state.
  - `site_architecture_diff_without_its_script_shows_the_changes`
    (roadmap) and `site_architecture_diff_without_its_script_shows_no_toggle`:
    with the script blocked, the section draws both revisions marked,
    and no toggle.
- `diff_markdown_ends_with_the_command_that_draws_it` (roadmap,
  `cli.rs`): the comment's last line is `docs --diff-from` with the merge
  base's full SHA.
- This repo's `[[docs.diff]]` entry and the tag fetch in `pages.yml`.

Docs: `CHANGELOG.md`, the README's `docs` section and the skill's config
reference for `[[docs.diff]]` and `--diff-from`, the skill version, and
the site's feature copy.

## Later

- `asbuilt diff <rev>` against the working tree, and `--exit-code`.

## Definition of Done

- The roadmap tests of both items pass and each item's `status` is
  `done`.
- This repo's `pull_request` job has posted the comment on a pull request
  and updated it on a second push, and the command on its last line,
  run at that pull request's head, draws the diff.
- The published tree's Curated views page shows `core` since `v0.4.0`
  with its toggle.
- The README, the skill, and the CHANGELOG describe `diff`,
  `[[docs.diff]]`, and `--diff-from`.
