//! Path resolution over an in-memory tree of targets and modules: which
//! module, and which item in it, a path written in some module refers
//! to. Pure functions; the tests build trees by hand. Re-exports are
//! followed by substitution to a fixed point, globs are consulted when
//! a direct lookup fails, and a path that stops at a segment that is
//! neither module nor re-export is attributed to the module reached
//! (the lenient stop), which is what keeps derive-generated names
//! resolvable.

use std::collections::{BTreeMap, BTreeSet};

use crate::visit::{Anchor, RawPath};
use crate::walk::ModulePath;

/// One compilation target: its own `crate::` namespace.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct TargetKey {
    pub crate_name: String,
    pub role: TargetRole,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum TargetRole {
    /// The lib (or proc-macro) target, or a bin-only package's `main.rs`.
    Main,
    /// A bin target beside a lib.
    Bin(String),
    /// A test or bench target.
    Tests(String),
    Examples(String),
}

impl TargetKey {
    pub fn main(crate_name: &str) -> Self {
        Self {
            crate_name: crate_name.to_string(),
            role: TargetRole::Main,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ResolveModule {
    pub children: BTreeSet<String>,
    pub defines: BTreeSet<String>,
    /// The functions, constants, and statics among `defines` that a path
    /// can name beside a child module of the same name.
    pub values: BTreeSet<String>,
    /// Every non-glob `use`, by local name.
    pub imports: BTreeMap<String, RawPath>,
    /// The subset of `imports` that is `pub` in some form.
    pub reexports: BTreeSet<String>,
    /// Glob imports in declaration order, with whether each is `pub`.
    pub globs: Vec<(RawPath, bool)>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ResolveTree {
    pub targets: BTreeMap<TargetKey, BTreeMap<ModulePath, ResolveModule>>,
    /// Per target, the crate names its code may start a path with, to
    /// the target each means.
    pub externs: BTreeMap<TargetKey, BTreeMap<String, TargetKey>>,
}

/// A module within a target.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Location {
    pub target: TargetKey,
    pub module: ModulePath,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved {
    pub module: Location,
    /// `None` when the path ends on the module itself.
    pub item: Option<String>,
}

/// Re-export hops before giving up. Real chains are a few hops; a cycle
/// does not compile; this only bounds a tree built from broken input.
pub const MAX_REEXPORT_HOPS: usize = 32;
const MAX_ALIAS_DEPTH: usize = 8;
const MAX_GLOB_DEPTH: usize = 8;

impl ResolveTree {
    /// Add a target with an empty root module.
    pub fn add_target(&mut self, key: TargetKey) {
        self.targets
            .entry(key)
            .or_default()
            .entry(vec![])
            .or_default();
    }

    /// Let code in `from` start a path with `name` to mean `to`.
    pub fn add_extern(&mut self, from: &TargetKey, name: &str, to: TargetKey) {
        self.externs
            .entry(from.clone())
            .or_default()
            .insert(name.to_string(), to);
    }

    /// The module at `path` in `target`, creating it and every missing
    /// ancestor (each registered as a child of its parent).
    pub fn module_mut(&mut self, target: &TargetKey, path: &[String]) -> &mut ResolveModule {
        let modules = self.targets.entry(target.clone()).or_default();
        for depth in 0..path.len() {
            modules
                .entry(path[..depth].to_vec())
                .or_default()
                .children
                .insert(path[depth].clone());
        }
        modules.entry(path.to_vec()).or_default()
    }

    pub fn module(&self, loc: &Location) -> Option<&ResolveModule> {
        self.targets.get(&loc.target)?.get(&loc.module)
    }

    /// The target `name` means at the start of a path written in `from`.
    fn extern_crate(&self, from: &TargetKey, name: &str) -> Option<&TargetKey> {
        self.externs.get(from)?.get(name)
    }
}

/// Where a path written in `from` starts, as an absolute
/// `(target, segments)`, or `None` for anything the model does not
/// cover (`std`, external crates, locals, generics).
///
/// `alias_depth` bounds import-alias chains within one module;
/// `glob_depth` is the glob recursion depth carried through any glob
/// lookup this anchor needs.
fn anchor_at(
    tree: &ResolveTree,
    from: &Location,
    path: &RawPath,
    alias_depth: usize,
    glob_depth: usize,
) -> Option<(TargetKey, Vec<String>)> {
    let segs = &path.segments;
    match &path.anchor {
        Anchor::Crate => Some((from.target.clone(), segs.clone())),
        Anchor::SelfMod => Some((from.target.clone(), [from.module.as_slice(), segs].concat())),
        Anchor::Super(n) => {
            if from.module.len() < *n {
                return None;
            }
            let base = &from.module[..from.module.len() - n];
            Some((from.target.clone(), [base, segs].concat()))
        }
        Anchor::Extern => {
            let key = tree.extern_crate(&from.target, segs.first()?)?;
            Some((key.clone(), segs[1..].to_vec()))
        }
        Anchor::Bare => {
            let first = segs.first()?;
            let module = tree.module(from)?;
            // A child module wins over an import of the same name, which
            // is a value (a function, a constant, or a static) or a macro;
            // the walk decides which of the two a last segment means. An
            // import that names a module can stand beside the child only
            // when `#[cfg]` switches between the two, and then it wins.
            if let Some(target_path) = module.imports.get(first)
                && (!module.children.contains(first)
                    || names_a_module(tree, from, target_path, alias_depth + 1, glob_depth))
            {
                if alias_depth >= MAX_ALIAS_DEPTH {
                    return None;
                }
                let (target, mut resolved) =
                    anchor_at(tree, from, target_path, alias_depth + 1, glob_depth)?;
                resolved.extend(segs[1..].iter().cloned());
                return Some((target, resolved));
            }
            if module.children.contains(first) || module.defines.contains(first) {
                return Some((from.target.clone(), [from.module.as_slice(), segs].concat()));
            }
            // A name a glob import of this module brings in; globs
            // shadow the extern prelude, so this comes before crate names.
            if let Some(provider) = via_globs(tree, from, first, from, glob_depth) {
                return Some((provider.target, [provider.module.as_slice(), segs].concat()));
            }
            let key = tree.extern_crate(&from.target, first)?;
            Some((key.clone(), segs[1..].to_vec()))
        }
    }
}

/// Whether `import`, written in `from`, names a module by its child
/// modules alone.
fn names_a_module(
    tree: &ResolveTree,
    from: &Location,
    import: &RawPath,
    alias_depth: usize,
    glob_depth: usize,
) -> bool {
    if alias_depth >= MAX_ALIAS_DEPTH {
        return false;
    }
    let Some((target, segs)) = anchor_at(tree, from, import, alias_depth, glob_depth) else {
        return false;
    };
    let Some(modules) = tree.targets.get(&target) else {
        return false;
    };
    (0..segs.len()).all(|k| {
        modules
            .get(&segs[..k])
            .is_some_and(|node| node.children.contains(&segs[k]))
    })
}

/// Which module reachable through `at`'s globs provides `name`, if any.
fn via_globs(
    tree: &ResolveTree,
    at: &Location,
    name: &str,
    visible_from: &Location,
    depth: usize,
) -> Option<Location> {
    if depth >= MAX_GLOB_DEPTH {
        return None;
    }
    let module = tree.module(at)?;
    for (glob, is_pub) in &module.globs {
        let own = at == visible_from;
        if !(*is_pub || own) {
            continue;
        }
        let Some(target) = resolve_at(tree, at, glob, Prefer::Module, depth + 1) else {
            continue;
        };
        if target.item.is_some() {
            continue;
        }
        let provider = target.module;
        let Some(pm) = tree.module(&provider) else {
            continue;
        };
        if pm.defines.contains(name) || pm.reexports.contains(name) || pm.children.contains(name) {
            return Some(provider);
        }
        if let Some(deeper) = via_globs(tree, &provider, name, visible_from, depth + 1) {
            return Some(deeper);
        }
    }
    None
}

/// What a path's last segment means where a child module and an item
/// share its name, as a module and a function can: they live in
/// different namespaces.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Prefer {
    /// A glob's path, which names a module, and the module reading of a
    /// `use`.
    Module,
    /// Any other path. One in an expression, a type, or a pattern never
    /// ends on a module.
    Item,
}

/// The module and item a path written in `from` names.
pub fn resolve(tree: &ResolveTree, from: &Location, path: &RawPath) -> Option<Resolved> {
    resolve_at(tree, from, path, Prefer::Item, 0)
}

/// What a `use` brings in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Imported {
    One(Resolved),
    /// Its last segment names a module and an item in another module.
    Both {
        module: Resolved,
        item: Resolved,
    },
}

/// What a `use` written in `from` brings in.
pub fn resolve_use(tree: &ResolveTree, from: &Location, path: &RawPath) -> Option<Imported> {
    let module = resolve_at(tree, from, path, Prefer::Module, 0)?;
    match resolve_at(tree, from, path, Prefer::Item, 0) {
        Some(item) if item.module != module.module => Some(Imported::Both { module, item }),
        _ => Some(Imported::One(module)),
    }
}

/// The import `node`, the module at `here` in `target`, makes under
/// `name`, if a path written in `from` may follow it: a re-export, or a
/// private import seen from inside the module that made it (`super::Y`
/// from a child).
fn followable_import<'a>(
    node: &'a ResolveModule,
    name: &str,
    target: &TargetKey,
    here: &ModulePath,
    from: &Location,
) -> Option<&'a RawPath> {
    let visible_privately = *target == from.target && from.module.starts_with(here);
    node.imports
        .get(name)
        .filter(|_| node.reexports.contains(name) || visible_privately)
}

fn resolve_at(
    tree: &ResolveTree,
    from: &Location,
    path: &RawPath,
    prefer: Prefer,
    glob_depth: usize,
) -> Option<Resolved> {
    let (mut target, mut segs) = anchor_at(tree, from, path, 0, glob_depth)?;
    // One pass to walk the path, plus one per re-export or glob hop.
    for _ in 0..=MAX_REEXPORT_HOPS {
        let modules = tree.targets.get(&target)?;
        let mut here: ModulePath = Vec::new();
        let mut k = 0;
        while k < segs.len() {
            let node = modules.get(&here)?;
            let name = &segs[k];
            if !node.children.contains(name) {
                break;
            }
            let item_wins = prefer == Prefer::Item
                && k + 1 == segs.len()
                && (node.values.contains(name)
                    || followable_import(node, name, &target, &here, from).is_some());
            if item_wins {
                break;
            }
            here.push(name.clone());
            k += 1;
        }
        let location = Location {
            target: target.clone(),
            module: here.clone(),
        };
        if k == segs.len() {
            return Some(Resolved {
                module: location,
                item: None,
            });
        }
        let node = modules.get(&here)?;
        let name = segs[k].clone();
        let rest = segs[k + 1..].to_vec();

        if let Some(import) = followable_import(node, &name, &target, &here, from) {
            let (t, mut s) = anchor_at(tree, &location, import, 0, glob_depth)?;
            s.extend(rest);
            target = t;
            segs = s;
            continue;
        }
        if node.defines.contains(&name) {
            return Some(Resolved {
                module: location,
                item: Some(name),
            });
        }
        if let Some(provider) = via_globs(tree, &location, &name, from, glob_depth) {
            let mut s = provider.module.clone();
            s.push(name);
            s.extend(rest);
            target = provider.target;
            segs = s;
            continue;
        }
        // The lenient stop: attributed to the module reached.
        return Some(Resolved {
            module: location,
            item: Some(name),
        });
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> RawPath {
        RawPath::parse(s).unwrap()
    }

    fn m(s: &str) -> ModulePath {
        if s.is_empty() {
            vec![]
        } else {
            s.split('.').map(str::to_string).collect()
        }
    }

    fn at(krate: &str, module: &str) -> Location {
        Location {
            target: TargetKey::main(krate),
            module: m(module),
        }
    }

    /// `app` with `protocol` (re-exporting `page::Page` and renaming
    /// `page::Frame` to `PageFrame`), `protocol.page` (defining `Page`
    /// and `Frame`), `consumer` (importing `crate::Page`), root
    /// re-exporting `protocol::Page`; and `other` importing `app`.
    fn playwright_like() -> ResolveTree {
        let mut t = ResolveTree::default();
        let app = TargetKey::main("app");
        let other = TargetKey::main("other");
        t.add_target(app.clone());
        t.add_target(other.clone());
        t.add_extern(&other, "app", app.clone());
        let root = t.module_mut(&app, &[]);
        root.imports.insert("Page".into(), p("protocol::Page"));
        root.reexports.insert("Page".into());
        let protocol = t.module_mut(&app, &m("protocol"));
        protocol.imports.insert("Page".into(), p("page::Page"));
        protocol
            .imports
            .insert("PageFrame".into(), p("page::Frame"));
        protocol
            .reexports
            .extend(["Page".to_string(), "PageFrame".to_string()]);
        let page = t.module_mut(&app, &m("protocol.page"));
        page.defines
            .extend(["Page".to_string(), "Frame".to_string()]);
        let consumer = t.module_mut(&app, &m("consumer"));
        consumer.imports.insert("Page".into(), p("crate::Page"));
        consumer
            .imports
            .insert("protocol".into(), p("crate::protocol"));
        t
    }

    fn resolved(
        tree: &ResolveTree,
        from: &Location,
        path: &str,
    ) -> Option<(String, String, Option<String>)> {
        resolve(tree, from, &p(path)).map(|r| {
            (
                r.module.target.crate_name,
                r.module.module.join("."),
                r.item,
            )
        })
    }

    #[test]
    fn a_crate_path_is_absolute_in_the_writing_crate() {
        let t = playwright_like();
        assert_eq!(
            resolved(&t, &at("app", "consumer"), "crate::protocol::page::Frame"),
            Some(("app".into(), "protocol.page".into(), Some("Frame".into())))
        );
    }

    #[test]
    fn a_self_path_is_relative_to_the_writing_module() {
        let t = playwright_like();
        assert_eq!(
            resolved(&t, &at("app", "protocol"), "self::page::Frame"),
            Some(("app".into(), "protocol.page".into(), Some("Frame".into())))
        );
    }

    #[test]
    fn super_climbs_one_module_per_repetition() {
        let t = playwright_like();
        assert_eq!(
            resolved(&t, &at("app", "protocol.page"), "super::super::consumer"),
            Some(("app".into(), "consumer".into(), None))
        );
        assert_eq!(
            resolved(&t, &at("app", "protocol.page"), "super::PageFrame"),
            Some(("app".into(), "protocol.page".into(), Some("Frame".into())))
        );
    }

    #[test]
    fn more_supers_than_depth_is_nothing() {
        let t = playwright_like();
        assert_eq!(
            resolved(&t, &at("app", "protocol"), "super::super::x"),
            None
        );
    }

    #[test]
    fn a_crate_name_first_segment_enters_that_crate() {
        let t = playwright_like();
        assert_eq!(
            resolved(&t, &at("other", ""), "app::protocol::page::Page"),
            Some(("app".into(), "protocol.page".into(), Some("Page".into())))
        );
        assert_eq!(
            resolved(&t, &at("other", ""), "::app::consumer"),
            Some(("app".into(), "consumer".into(), None))
        );
    }

    #[test]
    fn a_bare_child_module_is_self_relative() {
        let t = playwright_like();
        assert_eq!(
            resolved(&t, &at("app", "protocol"), "page::Frame"),
            Some(("app".into(), "protocol.page".into(), Some("Frame".into())))
        );
    }

    #[test]
    fn a_bare_import_alias_is_substituted() {
        let t = playwright_like();
        assert_eq!(
            resolved(&t, &at("app", "consumer"), "protocol::page::Frame"),
            Some(("app".into(), "protocol.page".into(), Some("Frame".into())))
        );
        assert_eq!(
            resolved(&t, &at("app", "consumer"), "Page::new"),
            Some(("app".into(), "protocol.page".into(), Some("Page".into())))
        );
    }

    #[test]
    fn std_unknown_crates_and_locals_are_nothing() {
        let t = playwright_like();
        assert_eq!(resolved(&t, &at("app", "consumer"), "std::fs::read"), None);
        assert_eq!(
            resolved(&t, &at("app", "consumer"), "serde::Serialize"),
            None
        );
        assert_eq!(resolved(&t, &at("app", "consumer"), "Vec"), None);
    }

    #[test]
    fn a_reexport_chain_lands_on_the_defining_module() {
        let t = playwright_like();
        // other -> app root (pub use protocol::Page) -> protocol (pub use page::Page) -> page
        assert_eq!(
            resolved(&t, &at("other", ""), "app::Page"),
            Some(("app".into(), "protocol.page".into(), Some("Page".into())))
        );
    }

    #[test]
    fn a_rename_resolves_to_the_original_item_name() {
        let t = playwright_like();
        assert_eq!(
            resolved(&t, &at("other", ""), "app::protocol::PageFrame"),
            Some(("app".into(), "protocol.page".into(), Some("Frame".into())))
        );
    }

    #[test]
    fn trailing_segments_after_the_item_are_not_consumed() {
        let t = playwright_like();
        assert_eq!(
            resolved(&t, &at("other", ""), "app::Page::new"),
            Some(("app".into(), "protocol.page".into(), Some("Page".into())))
        );
    }

    #[test]
    fn a_path_ending_on_a_module_has_no_item() {
        let t = playwright_like();
        assert_eq!(
            resolved(&t, &at("app", "consumer"), "crate::protocol"),
            Some(("app".into(), "protocol".into(), None))
        );
        assert_eq!(
            resolved(&t, &at("other", ""), "app"),
            Some(("app".into(), "".into(), None))
        );
    }

    #[test]
    fn a_glob_reexport_is_followed_when_the_direct_lookup_fails() {
        let mut t = ResolveTree::default();
        let app = TargetKey::main("app");
        t.add_target(app.clone());
        t.module_mut(&app, &m("a")).globs.push((p("inner"), true));
        t.module_mut(&app, &m("a.inner"))
            .defines
            .insert("Thing".into());
        t.module_mut(&app, &m("b"));
        assert_eq!(
            resolved(&t, &at("app", "b"), "crate::a::Thing"),
            Some(("app".into(), "a.inner".into(), Some("Thing".into())))
        );
    }

    #[test]
    fn a_glob_is_followed_to_a_name_the_provider_reexports() {
        let mut t = ResolveTree::default();
        let app = TargetKey::main("app");
        t.add_target(app.clone());
        t.module_mut(&app, &m("a")).globs.push((p("inner"), true));
        let inner = t.module_mut(&app, &m("a.inner"));
        inner
            .imports
            .insert("Thing".into(), p("crate::deep::Thing"));
        inner.reexports.insert("Thing".into());
        t.module_mut(&app, &m("deep"))
            .defines
            .insert("Thing".into());
        assert_eq!(
            resolved(&t, &at("app", ""), "crate::a::Thing"),
            Some(("app".into(), "deep".into(), Some("Thing".into())))
        );
    }

    #[test]
    fn a_glob_is_followed_to_a_child_module_of_the_provider() {
        let mut t = ResolveTree::default();
        let app = TargetKey::main("app");
        t.add_target(app.clone());
        t.module_mut(&app, &m("a")).globs.push((p("inner"), true));
        t.module_mut(&app, &m("a.inner.sub"))
            .defines
            .insert("X".into());
        assert_eq!(
            resolved(&t, &at("app", ""), "crate::a::sub::X"),
            Some(("app".into(), "a.inner.sub".into(), Some("X".into())))
        );
    }

    #[test]
    fn a_glob_is_followed_through_a_second_glob() {
        let mut t = ResolveTree::default();
        let app = TargetKey::main("app");
        t.add_target(app.clone());
        t.module_mut(&app, &m("a")).globs.push((p("inner"), true));
        t.module_mut(&app, &m("a.inner"))
            .globs
            .push((p("crate::deep"), true));
        t.module_mut(&app, &m("deep"))
            .defines
            .insert("Thing".into());
        assert_eq!(
            resolved(&t, &at("app", ""), "crate::a::Thing"),
            Some(("app".into(), "deep".into(), Some("Thing".into())))
        );
    }

    #[test]
    fn a_glob_that_provides_nothing_leaves_the_lenient_stop() {
        let mut t = ResolveTree::default();
        let app = TargetKey::main("app");
        t.add_target(app.clone());
        t.module_mut(&app, &m("a")).globs.push((p("inner"), true));
        t.module_mut(&app, &m("a.inner"));
        assert_eq!(
            resolved(&t, &at("app", ""), "crate::a::Generated"),
            Some(("app".into(), "a".into(), Some("Generated".into())))
        );
    }

    #[test]
    fn a_private_glob_serves_only_its_own_module() {
        let mut t = ResolveTree::default();
        let app = TargetKey::main("app");
        t.add_target(app.clone());
        t.module_mut(&app, &m("a"))
            .globs
            .push((p("crate::x"), false));
        t.module_mut(&app, &m("x")).defines.insert("Thing".into());
        // Through the module that wrote the glob: found.
        assert_eq!(
            resolved(&t, &at("app", "a"), "self::Thing"),
            Some(("app".into(), "x".into(), Some("Thing".into())))
        );
        // From elsewhere: the lenient stop at `a`.
        assert_eq!(
            resolved(&t, &at("app", ""), "crate::a::Thing"),
            Some(("app".into(), "a".into(), Some("Thing".into())))
        );
    }

    /// `m0` re-exports `X` from `m1`, which re-exports it from `m2`, ...
    /// up to `m<hops>`, which defines it.
    fn reexport_chain(hops: usize) -> ResolveTree {
        let mut t = ResolveTree::default();
        let app = TargetKey::main("app");
        t.add_target(app.clone());
        for i in 0..hops {
            let node = t.module_mut(&app, &m(&format!("m{i}")));
            node.imports
                .insert("X".into(), p(&format!("crate::m{}::X", i + 1)));
            node.reexports.insert("X".into());
        }
        t.module_mut(&app, &m(&format!("m{hops}")))
            .defines
            .insert("X".into());
        t
    }

    #[test]
    fn a_chain_of_exactly_the_maximum_hops_resolves() {
        let t = reexport_chain(MAX_REEXPORT_HOPS);
        assert_eq!(
            resolved(&t, &at("app", ""), "crate::m0::X"),
            Some((
                "app".into(),
                format!("m{MAX_REEXPORT_HOPS}"),
                Some("X".into())
            ))
        );
    }

    #[test]
    fn a_chain_one_hop_past_the_maximum_is_nothing() {
        let t = reexport_chain(MAX_REEXPORT_HOPS + 1);
        assert_eq!(resolved(&t, &at("app", ""), "crate::m0::X"), None);
    }

    /// `a` globs `g1`, `g1` globs `g2`, ... `g<depth>` defines `Thing`.
    fn glob_chain(depth: usize) -> ResolveTree {
        let mut t = ResolveTree::default();
        let app = TargetKey::main("app");
        t.add_target(app.clone());
        t.module_mut(&app, &m("a"))
            .globs
            .push((p("crate::g1"), true));
        for i in 1..depth {
            t.module_mut(&app, &m(&format!("g{i}")))
                .globs
                .push((p(&format!("crate::g{}", i + 1)), true));
        }
        t.module_mut(&app, &m(&format!("g{depth}")))
            .defines
            .insert("Thing".into());
        t
    }

    #[test]
    fn a_glob_chain_of_exactly_the_maximum_depth_resolves() {
        let t = glob_chain(MAX_GLOB_DEPTH);
        assert_eq!(
            resolved(&t, &at("app", ""), "crate::a::Thing"),
            Some((
                "app".into(),
                format!("g{MAX_GLOB_DEPTH}"),
                Some("Thing".into())
            ))
        );
    }

    #[test]
    fn a_glob_chain_one_past_the_maximum_depth_stops_leniently() {
        let t = glob_chain(MAX_GLOB_DEPTH + 1);
        assert_eq!(
            resolved(&t, &at("app", ""), "crate::a::Thing"),
            Some(("app".into(), "a".into(), Some("Thing".into())))
        );
    }

    #[test]
    fn a_glob_cycle_stops_leniently() {
        let mut t = ResolveTree::default();
        let app = TargetKey::main("app");
        t.add_target(app.clone());
        t.module_mut(&app, &m("a"))
            .globs
            .push((p("crate::b"), true));
        t.module_mut(&app, &m("b"))
            .globs
            .push((p("crate::a"), true));
        assert_eq!(
            resolved(&t, &at("app", ""), "crate::a::Thing"),
            Some(("app".into(), "a".into(), Some("Thing".into())))
        );
    }

    #[test]
    fn a_glob_whose_own_path_needs_a_glob_in_a_cycle_stops_leniently() {
        // Neither glob path resolves directly: `a`'s needs `b`'s globs
        // and `b`'s needs `a`'s, so only the depth carried into each
        // path's resolution ends the recursion.
        let mut t = ResolveTree::default();
        let app = TargetKey::main("app");
        t.add_target(app.clone());
        t.module_mut(&app, &m("a"))
            .globs
            .push((p("crate::b::y"), true));
        t.module_mut(&app, &m("b"))
            .globs
            .push((p("crate::a::x"), true));
        assert_eq!(
            resolved(&t, &at("app", ""), "crate::a::Thing"),
            Some(("app".into(), "a".into(), Some("Thing".into())))
        );
    }

    #[test]
    fn a_bare_name_from_a_glob_import_resolves_in_the_writing_module() {
        let mut t = ResolveTree::default();
        let app = TargetKey::main("app");
        t.add_target(app.clone());
        t.module_mut(&app, &m("a")).defines.insert("Thing".into());
        t.module_mut(&app, &m("b"))
            .globs
            .push((p("crate::a"), false));
        assert_eq!(
            resolved(&t, &at("app", "b"), "Thing::new"),
            Some(("app".into(), "a".into(), Some("Thing".into())))
        );
        assert_eq!(
            resolved(&t, &at("app", "b"), "Thing"),
            Some(("app".into(), "a".into(), Some("Thing".into())))
        );
    }

    #[test]
    fn a_glob_import_shadows_a_crate_name() {
        let mut t = ResolveTree::default();
        let app = TargetKey::main("app");
        let other = TargetKey::main("other");
        t.add_target(app.clone());
        t.add_target(other.clone());
        t.add_extern(&app, "other", other);
        t.module_mut(&app, &m("a.other"));
        t.module_mut(&app, &m("b"))
            .globs
            .push((p("crate::a"), false));
        assert_eq!(
            resolved(&t, &at("app", "b"), "other::X"),
            Some(("app".into(), "a.other".into(), Some("X".into())))
        );
    }

    #[test]
    fn a_glob_whose_path_is_only_reachable_through_a_glob_in_a_cycle_terminates() {
        let mut t = ResolveTree::default();
        let app = TargetKey::main("app");
        t.add_target(app.clone());
        t.module_mut(&app, &m("a"))
            .globs
            .push((p("b_alias"), false));
        t.module_mut(&app, &m("b"))
            .globs
            .push((p("a_alias"), false));
        assert_eq!(resolved(&t, &at("app", "a"), "Thing"), None);
    }

    #[test]
    fn a_reexport_cycle_stops_at_the_bound() {
        let mut t = ResolveTree::default();
        let app = TargetKey::main("app");
        t.add_target(app.clone());
        let a = t.module_mut(&app, &m("a"));
        a.imports.insert("X".into(), p("crate::b::X"));
        a.reexports.insert("X".into());
        let b = t.module_mut(&app, &m("b"));
        b.imports.insert("X".into(), p("crate::a::X"));
        b.reexports.insert("X".into());
        assert_eq!(resolved(&t, &at("app", ""), "crate::a::X"), None);
    }

    #[test]
    fn a_private_import_is_followed_from_inside_its_module_and_stops_from_outside() {
        let mut t = ResolveTree::default();
        let app = TargetKey::main("app");
        t.add_target(app.clone());
        t.module_mut(&app, &m("a"))
            .imports
            .insert("Y".into(), p("crate::x::Y"));
        t.module_mut(&app, &m("a.b"));
        t.module_mut(&app, &m("x")).defines.insert("Y".into());
        assert_eq!(
            resolved(&t, &at("app", "a.b"), "super::Y"),
            Some(("app".into(), "x".into(), Some("Y".into())))
        );
        assert_eq!(
            resolved(&t, &at("app", ""), "crate::a::Y"),
            Some(("app".into(), "a".into(), Some("Y".into())))
        );
    }

    #[test]
    fn an_alias_that_names_another_alias_in_the_same_module_is_followed() {
        let mut t = ResolveTree::default();
        let app = TargetKey::main("app");
        t.add_target(app.clone());
        let root = t.module_mut(&app, &[]);
        root.imports.insert("p".into(), p("crate::protocol"));
        root.imports.insert("q".into(), p("p::page"));
        t.module_mut(&app, &m("protocol.page"))
            .defines
            .insert("Page".into());
        assert_eq!(
            resolved(&t, &at("app", ""), "q::Page"),
            Some(("app".into(), "protocol.page".into(), Some("Page".into())))
        );
    }

    #[test]
    fn a_self_referential_alias_is_nothing() {
        let mut t = ResolveTree::default();
        let app = TargetKey::main("app");
        t.add_target(app.clone());
        t.module_mut(&app, &[])
            .imports
            .insert("p".into(), p("p::x"));
        assert_eq!(resolved(&t, &at("app", ""), "p::Y"), None);
    }

    #[test]
    fn a_test_target_has_its_own_crate_namespace_but_no_name() {
        let mut t = ResolveTree::default();
        let lib = TargetKey::main("app");
        let tests = TargetKey {
            crate_name: "app".into(),
            role: TargetRole::Tests("smoke".into()),
        };
        t.add_target(lib.clone());
        t.add_target(tests.clone());
        t.add_extern(&tests, "app", lib.clone());
        t.module_mut(&tests, &m("common"))
            .defines
            .insert("Server".into());
        t.module_mut(&lib, &m("api")).defines.insert("Api".into());
        let from = Location {
            target: tests.clone(),
            module: vec![],
        };
        let r = resolve(&t, &from, &p("crate::common::Server")).unwrap();
        assert_eq!((r.module.target, r.item), (tests, Some("Server".into())));
        let r = resolve(&t, &from, &p("app::api::Api")).unwrap();
        assert_eq!((r.module.target, r.item), (lib, Some("Api".into())));
    }

    /// `app` declaring `other` under the name `base`, and `tool`
    /// declaring nothing; `other` defines `X` at its root.
    fn base_declared_by_app() -> ResolveTree {
        let mut t = ResolveTree::default();
        let app = TargetKey::main("app");
        let other = TargetKey::main("other");
        t.add_target(app.clone());
        t.add_target(TargetKey::main("tool"));
        t.add_target(other.clone());
        t.module_mut(&other, &[]).defines.insert("X".into());
        t.add_extern(&app, "base", other);
        t
    }

    #[test]
    fn a_crate_resolves_under_the_name_the_referring_target_gives_it() {
        assert_eq!(
            resolved(&base_declared_by_app(), &at("app", ""), "base::X"),
            Some(("other".into(), "".into(), Some("X".into())))
        );
    }

    #[test]
    fn a_crate_name_the_referring_target_does_not_declare_resolves_to_nothing() {
        assert_eq!(
            resolved(&base_declared_by_app(), &at("tool", ""), "other::X"),
            None
        );
    }

    #[test]
    fn a_name_another_target_declares_resolves_to_nothing() {
        assert_eq!(
            resolved(&base_declared_by_app(), &at("tool", ""), "base::X"),
            None
        );
    }

    /// `app` with a module `x` (defining `thing`) beside `pub use
    /// inner::x`, a function, and a module `emit` (defining the function
    /// `emit`) beside `pub use emit::emit`; and `other` importing `app`.
    fn module_and_fn_share_a_name() -> ResolveTree {
        let mut t = ResolveTree::default();
        let app = TargetKey::main("app");
        let other = TargetKey::main("other");
        t.add_target(app.clone());
        t.add_target(other.clone());
        t.add_extern(&other, "app", app.clone());
        let root = t.module_mut(&app, &[]);
        root.imports.insert("x".into(), p("inner::x"));
        root.reexports.insert("x".into());
        root.imports.insert("emit".into(), p("emit::emit"));
        root.reexports.insert("emit".into());
        t.module_mut(&app, &m("inner")).defines.insert("x".into());
        t.module_mut(&app, &m("x")).defines.insert("thing".into());
        t.module_mut(&app, &m("emit")).defines.insert("emit".into());
        t
    }

    /// `app` with `a` importing `crate::f::x` privately beside its child
    /// module `a.x`, and `f` defining `x`.
    fn private_import_beside_a_child_module() -> ResolveTree {
        let mut t = ResolveTree::default();
        let app = TargetKey::main("app");
        t.add_target(app.clone());
        t.module_mut(&app, &m("a"))
            .imports
            .insert("x".into(), p("crate::f::x"));
        t.module_mut(&app, &m("a.x"));
        t.module_mut(&app, &m("f")).defines.insert("x".into());
        t
    }

    #[test]
    fn a_last_segment_naming_a_module_and_a_reexported_item_is_the_item() {
        assert_eq!(
            resolved(&module_and_fn_share_a_name(), &at("other", ""), "app::x"),
            Some(("app".into(), "inner".into(), Some("x".into())))
        );
    }

    #[test]
    fn a_segment_before_the_last_naming_a_module_and_an_item_is_the_module() {
        assert_eq!(
            resolved(
                &module_and_fn_share_a_name(),
                &at("other", ""),
                "app::x::thing"
            ),
            Some(("app".into(), "x".into(), Some("thing".into())))
        );
    }

    #[test]
    fn a_last_segment_naming_a_module_and_a_defined_value_is_the_value() {
        let mut t = ResolveTree::default();
        let app = TargetKey::main("app");
        t.add_target(app.clone());
        let root = t.module_mut(&app, &[]);
        root.defines.insert("x".into());
        root.values.insert("x".into());
        t.module_mut(&app, &m("x"));
        assert_eq!(
            resolved(&t, &at("app", ""), "crate::x"),
            Some(("app".into(), "".into(), Some("x".into())))
        );
    }

    #[test]
    fn a_last_segment_naming_a_module_and_a_defined_item_that_is_no_value_is_the_module() {
        // A macro, or an item inside a function body: `defines` holds it,
        // `values` does not.
        let mut t = ResolveTree::default();
        let app = TargetKey::main("app");
        t.add_target(app.clone());
        t.module_mut(&app, &[]).defines.insert("x".into());
        t.module_mut(&app, &m("x"));
        assert_eq!(
            resolved(&t, &at("app", ""), "crate::x"),
            Some(("app".into(), "x".into(), None))
        );
    }

    #[test]
    fn a_last_segment_naming_a_module_and_a_private_import_is_the_module_from_outside() {
        assert_eq!(
            resolved(
                &private_import_beside_a_child_module(),
                &at("app", ""),
                "crate::a::x"
            ),
            Some(("app".into(), "a.x".into(), None))
        );
    }

    #[test]
    fn a_reexport_of_a_function_from_the_module_of_the_same_name_is_followed_into_the_module() {
        assert_eq!(
            resolved(&module_and_fn_share_a_name(), &at("other", ""), "app::emit"),
            Some(("app".into(), "emit".into(), Some("emit".into())))
        );
    }

    #[test]
    fn a_bare_name_naming_a_child_module_and_an_import_is_the_import_from_inside() {
        assert_eq!(
            resolved(
                &private_import_beside_a_child_module(),
                &at("app", "a"),
                "x"
            ),
            Some(("app".into(), "f".into(), Some("x".into())))
        );
    }

    #[test]
    fn a_use_whose_last_segment_names_a_module_and_an_item_elsewhere_brings_in_both() {
        let t = module_and_fn_share_a_name();
        assert_eq!(
            resolve_use(&t, &at("other", ""), &p("app::x")),
            Some(Imported::Both {
                module: Resolved {
                    module: at("app", "x"),
                    item: None
                },
                item: Resolved {
                    module: at("app", "inner"),
                    item: Some("x".into())
                },
            })
        );
    }

    #[test]
    fn a_use_whose_item_reading_leaves_the_model_is_the_module() {
        let mut t = module_and_fn_share_a_name();
        let app = TargetKey::main("app");
        let root = t.module_mut(&app, &[]);
        root.imports.insert("spawn".into(), p("std::mem::drop"));
        root.reexports.insert("spawn".into());
        t.module_mut(&app, &m("spawn"));
        assert_eq!(
            resolve_use(&t, &at("other", ""), &p("app::spawn")),
            Some(Imported::One(Resolved {
                module: at("app", "spawn"),
                item: None
            }))
        );
    }

    #[test]
    fn a_use_whose_module_and_item_readings_land_in_one_module_is_that_module() {
        let t = module_and_fn_share_a_name();
        assert_eq!(
            resolve_use(&t, &at("other", ""), &p("app::emit")),
            Some(Imported::One(Resolved {
                module: at("app", "emit"),
                item: None
            }))
        );
    }

    #[test]
    fn a_use_of_a_module_is_the_module() {
        let t = module_and_fn_share_a_name();
        assert_eq!(
            resolve_use(&t, &at("other", ""), &p("app::inner")),
            Some(Imported::One(Resolved {
                module: at("app", "inner"),
                item: None
            }))
        );
    }

    #[test]
    fn a_glob_whose_path_names_a_module_and_an_item_is_followed_into_the_module() {
        let mut t = ResolveTree::default();
        let app = TargetKey::main("app");
        t.add_target(app.clone());
        let root = t.module_mut(&app, &[]);
        root.defines.insert("inner".into());
        root.globs.push((p("inner"), true));
        t.module_mut(&app, &m("inner"))
            .defines
            .insert("Thing".into());
        assert_eq!(
            resolved(&t, &at("app", ""), "crate::Thing"),
            Some(("app".into(), "inner".into(), Some("Thing".into())))
        );
    }

    #[test]
    fn a_glob_of_a_name_that_is_a_module_and_an_imported_function_is_followed_into_the_module() {
        let mut t = ResolveTree::default();
        let app = TargetKey::main("app");
        t.add_target(app.clone());
        let root = t.module_mut(&app, &[]);
        root.imports.insert("inner".into(), p("crate::f::inner"));
        root.globs.push((p("inner"), true));
        t.module_mut(&app, &m("f")).defines.insert("inner".into());
        t.module_mut(&app, &m("inner"))
            .defines
            .insert("Thing".into());
        assert_eq!(
            resolved(&t, &at("app", ""), "crate::Thing"),
            Some(("app".into(), "inner".into(), Some("Thing".into())))
        );
    }

    #[test]
    fn an_import_that_names_a_module_wins_over_a_child_module_of_the_same_name() {
        // `#[cfg(feature = "a")] mod backend;` beside
        // `#[cfg(not(feature = "a"))] use crate::fallback as backend;`.
        let mut t = ResolveTree::default();
        let app = TargetKey::main("app");
        t.add_target(app.clone());
        t.module_mut(&app, &m("switch"))
            .imports
            .insert("backend".into(), p("crate::fallback"));
        t.module_mut(&app, &m("switch.backend"));
        t.module_mut(&app, &m("fallback"))
            .defines
            .insert("go".into());
        assert_eq!(
            resolved(&t, &at("app", "switch"), "backend::go"),
            Some(("app".into(), "fallback".into(), Some("go".into())))
        );
    }

    #[test]
    fn module_mut_registers_every_ancestor_as_a_child_of_its_parent() {
        let mut t = ResolveTree::default();
        let app = TargetKey::main("app");
        t.add_target(app.clone());
        t.module_mut(&app, &m("a.b.c"));
        assert_eq!(
            t.module(&at("app", "")).unwrap().children,
            BTreeSet::from(["a".to_string()])
        );
        assert_eq!(
            t.module(&at("app", "a")).unwrap().children,
            BTreeSet::from(["b".to_string()])
        );
        assert!(t.module(&at("app", "a.b.c")).is_some());
    }
}
