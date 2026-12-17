// asbuilt's layout run: `node layout.mjs <dir> <likec4 version>` writes an
// SVG beside every `.dot` file in <dir>, laid out by the WebAssembly
// Graphviz that LikeC4 ships. asbuilt runs it through `npx -p` with the
// LikeC4 its other calls use (the pinned `likec4@<version>`, or the
// package `[likec4]` names, which must be named `likec4`), which puts
// that install's `node_modules/.bin` on PATH but does not make it
// importable from here: a bare import resolves from this file's own
// directory. So LikeC4 is found beside a PATH entry, and only at
// <version> (a project's own `node_modules/.bin` can come first on PATH
// with another), and `@hpcc-js/wasm-graphviz` is resolved from it, which
// is the copy LikeC4 itself lays out with.
//
// Exit 0 when every view is laid out; 1 naming the view Graphviz could
// not lay out; 2 when the directory or LikeC4 cannot be found.

import { existsSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { delimiter, dirname, join } from "node:path";
import { pathToFileURL } from "node:url";

function likec4Manifest(version) {
  for (const entry of (process.env.PATH ?? "").split(delimiter)) {
    const manifest = join(dirname(entry), "likec4", "package.json");
    try {
      if (JSON.parse(readFileSync(manifest, "utf8")).version === version) {
        return manifest;
      }
    } catch {
      // No LikeC4 here, or not one that parses: try the next entry.
    }
  }
  return null;
}

const [dotDir, version] = process.argv.slice(2);
if (dotDir === undefined || !existsSync(dotDir)) {
  console.error(`asbuilt layout: no directory of .dot files: ${dotDir ?? "(none given)"}`);
  process.exit(2);
}
const manifest = likec4Manifest(version);
if (manifest === null) {
  console.error(`asbuilt layout: likec4 ${version} is not installed beside any PATH entry; run this through npx -p with the LikeC4 install of that version, as asbuilt does`);
  process.exit(2);
}

const entry = createRequire(manifest).resolve("@hpcc-js/wasm-graphviz");
const { Graphviz } = await import(pathToFileURL(entry).href);
const graphviz = await Graphviz.load();
const views = readdirSync(dotDir).filter((name) => name.endsWith(".dot")).sort();
for (const name of views) {
  let svg;
  try {
    svg = graphviz.dot(readFileSync(join(dotDir, name), "utf8"), "svg");
  } catch (err) {
    console.error(`Graphviz ${graphviz.version()} could not lay out ${name}: ${err?.message ?? err}`);
    process.exit(1);
  }
  writeFileSync(join(dotDir, name.replace(/\.dot$/, ".svg")), svg);
}
