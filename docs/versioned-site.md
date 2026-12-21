# Versioned landing site (padamson.github.io/asbuilt)

The landing page is published per version so a visitor on any release
sees the site as it shipped (except the roadmap, which is always main's;
see below), with a dropdown to switch versions and a
banner when they are not on the latest stable. Every snapshot carries
this repo's own architecture documentation under `architecture/`, the
output of `asbuilt docs` over the committed model.

## Layout (on the `gh-pages` branch)

The repo is served as project Pages, so every path below sits under
`/asbuilt/`:

```
/asbuilt/                       root redirect → newest /asbuilt/vX.Y.Z/ (or /asbuilt/dev/ before the first release)
/asbuilt/versions.json          { "latest": "X.Y.Z", "versions": ["X.Y.Z", … newest-first] }
/asbuilt/v0.1.0/                immutable release snapshot
/asbuilt/v0.1.0/architecture/   `asbuilt docs` for that release
/asbuilt/dev/                   main HEAD (unreleased preview)
/asbuilt/dev/roadmap.json       main's roadmap, which every version fetches
/asbuilt/.nojekyll
```

The SPA reads `/asbuilt/versions.json` at runtime to populate the
dropdown (so an old snapshot still lists versions released after it was
built) and compares its own build-time `SITE_VERSION` to `latest` to
decide whether to show the "newer release available" or "unreleased dev
build" banner. `crates/site/src/version.rs` holds the one runtime copy
of the prefix (`SITE_PREFIX`); every other asset path in the app is
relative, so a snapshot mounts anywhere.

The roadmap works the same way. Its data is `crates/site/public/roadmap.json`,
which Trunk copies to every build's root, so the `dev` build publishes main's
copy at `/asbuilt/dev/roadmap.json`. The dev build shows its own copy, which is
main's. A release snapshot fetches the dev one and shows it, saying it is
main's, so the roadmap is current whichever version a visitor views; it shows
nothing until the fetch answers, and its own copy only if the fetch fails (a
local preview), so it never shows its release's roadmap as current. A status or
column a newer main adds reads as unknown rather than failing the fetch, and a
key it adds is dropped: v0.2.0 and v0.3.0 show main's items without their
acceptance criteria, which only later snapshots draw.
v0.2.0 was rebuilt once for this, from the tag `site-v0.2.0`: the v0.2.0
release with only the live-roadmap change applied, so its snapshot is otherwise
as it shipped (republish with `gh workflow run pages.yml -f version=0.2.0 --ref
site-v0.2.0`). v0.1.0 has no roadmap section, so nothing on it goes stale.

## How a build knows its version

`crates/site/build.rs` reads the `SITE_VERSION` env var and bakes it in
via `env!("SITE_VERSION")`. The deploy sets it: `dev` for the main-HEAD
build, the release version (`0.1.0`) for a snapshot. Each snapshot is
built with `trunk build --public-url /asbuilt/<dest>/` so its assets
resolve under the subpath.

## Deploy ([.github/workflows/pages.yml](../.github/workflows/pages.yml))

One job: lint the site crates, and write this repo's `asbuilt docs` tree
into `crates/site/public/architecture/`, which Trunk copies into every
build. That run draws the views, and the context view is copied out of
it as the landing page's example figure. Then build a root-served `SITE_VERSION=dev` site
and run the playwright-rs **dogfood gate** against it.
Then build the target snapshot the same way, serve it under its real
base path for the snapshot tests (assets resolve, release-only rendering,
the architecture section links every crate and embeds a view that
loads), drop it into the `gh-pages` worktree under `/<dest>/`, regenerate
`versions.json` and the root redirect
([deploy/update-manifest.sh](../crates/site/deploy/update-manifest.sh)
with the `/asbuilt` prefix), and commit.

Triggers:
- **push to `main`** touching `crates/**`, `docs/architecture/**`,
  `asbuilt.toml`, `brand/**`, or the workflow → rebuilds `/asbuilt/dev/`. The paths
  are that wide because the documentation is generated from the code.
- **pull request** → runs both gates and deploys nothing. It is a
  required check, so it has no paths filter.
- **`workflow_dispatch` with `version=X.Y.Z`** → publishes
  `/asbuilt/vX.Y.Z/` from the checked-out source.

## One-time bootstrap

1. The first push to `main` after the workflow lands publishes
   `/asbuilt/dev/`, creating `gh-pages` with the manifest (empty
   `latest`) and a root redirect to `dev/`.
2. **Repo setting (manual):** Settings → Pages → Build and deployment →
   Source: **Deploy from a branch** → Branch: **`gh-pages` / (root)**.
   Or:
   ```
   gh api -X POST repos/padamson/asbuilt/pages -f build_type=legacy -f 'source[branch]=gh-pages' -f 'source[path]=/'
   ```

## Per release

After tagging `vX.Y.Z`, publish its snapshot from the tagged source:

```
gh workflow run pages.yml -f version=X.Y.Z --ref vX.Y.Z
```

This builds `/asbuilt/vX.Y.Z/`, makes it the new `latest` (root redirect
and manifest), and leaves older snapshots untouched. It is step 7 of the
release process in `AGENTS.md`.

## Running the gates locally

The e2e tests need a Trunk-built site and a Chromium that playwright-rs
installed (`cargo install --locked playwright-rs --version 0.20.1
--features cli && playwright-rs install chromium`), and this repo's tags
(`git fetch --tags`), since `asbuilt docs` reads the committed model at
the tag each `[[docs.diff]]` entry in `asbuilt.toml` names. The sequence
the workflow runs, from the repo root:

```
cargo run -p asbuilt -- docs -o crates/site/public/architecture && cp docs/architecture/views/context.svg crates/site/public/views/
(cd crates/site && SITE_VERSION=dev trunk build --release)
cargo nextest run --manifest-path crates/site-e2e/Cargo.toml --config-file .config/nextest.toml \
  --run-ignored only -E 'test(/^site_/) and not test(/^site_(deployed_snapshot|architecture)/)'
(cd crates/site && SITE_VERSION=dev trunk build --release --public-url /asbuilt/dev/ --dist dist-snapshot)
SNAPSHOT_DIST=$PWD/crates/site/dist-snapshot SNAPSHOT_BASE=/asbuilt/dev/ SNAPSHOT_VERSION=dev \
  cargo nextest run --manifest-path crates/site-e2e/Cargo.toml --config-file .config/nextest.toml \
  --run-ignored only -E 'test(/^site_(deployed_snapshot|architecture)/)'
```

A Claude Code session cannot run them: Chromium does not launch under
the macOS sandbox. Run them from a plain terminal, or let the pull
request's Pages job run them.
