//! Path resolution over an in-memory tree of targets and modules: which
//! module, and which item in it, a path written in some module refers
//! to. Pure functions; the tests build trees by hand. A name is looked up
//! in both of Rust's namespaces at once, types (modules among them) and
//! values: first what the module defines and imports, then what its
//! globs bring in, each import followed to what it names. A segment with
//! more after it takes the type, the last takes what the path means, and
//! a path that stops at a name nothing binds is attributed to the module
//! reached (the lenient stop), which is what keeps derive-generated names
//! resolvable.

use std::cell::Cell;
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
    /// The structs, enums, unions, traits, and type aliases among
    /// `defines` that a path can name.
    pub types: BTreeSet<String>,
    /// The functions, constants, and statics among `defines` that a path
    /// can name.
    pub values: BTreeSet<String>,
    /// The modules and items in the namespace types share whose
    /// visibility stops at a module, to that module: code in it and in
    /// the modules inside it sees them.
    pub restricted_types: BTreeMap<String, ModulePath>,
    /// The items among `values` whose visibility stops at a module.
    pub restricted_values: BTreeMap<String, ModulePath>,
    /// The last non-glob `use` of each local name other than
    /// `x::{self}`: an earlier one is a `#[cfg]` alternative or a `use` in
    /// another function body.
    pub imports: BTreeMap<String, Import>,
    /// The last `use a::x::{self}` of each local name: the module alone,
    /// which may share its name with an item one of `imports` brings in.
    pub module_imports: BTreeMap<String, Import>,
    /// The names whose `module_imports` entry comes after their `imports`
    /// entry.
    pub module_imports_later: BTreeSet<String>,
    /// Glob imports in declaration order, with whether each is `pub`.
    pub globs: Vec<(RawPath, bool)>,
}

/// One non-glob `use` of a name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Import {
    pub path: RawPath,
    /// `pub` in some form.
    pub reexport: bool,
}

impl Import {
    /// Whether the path starts with the bare name `alias`.
    fn starts_with(&self, alias: &str) -> bool {
        self.path.anchor == Anchor::Bare && self.path.segments.first().is_some_and(|s| s == alias)
    }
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
/// Glob hops before giving up, for the same reason.
const MAX_GLOB_DEPTH: usize = 8;
/// Imports one resolution follows before giving up. Surveys of real
/// workspaces follow four at most; two imports of one name whose paths
/// pass back through it double the count at every hop, and this bounds
/// that.
const MAX_FOLLOWS: usize = 1024;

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

/// What a path's last segment means where a module and an item share its
/// name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Prefer {
    /// A glob's path, which names a module, and the module reading of a
    /// `use`.
    Module,
    /// Any other path. One in an expression, a type, or a pattern never
    /// ends on a module.
    Item,
}

/// What a name is bound to, in one namespace.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Bound {
    Module(Location),
    Item(Resolved),
    /// A name in the module reached that nothing the model records binds
    /// (the lenient stop): an item of a kind the model cannot tell.
    Unknown(Resolved),
    /// Something outside the model: `std`, an external crate, or a chain
    /// of imports past the hop bound.
    Outside,
}

impl Bound {
    fn in_model(&self) -> bool {
        !matches!(self, Bound::Outside)
    }

    /// How much the binding says: nothing the model has, a name in a
    /// module the model reaches, or a module or item it records.
    fn rank(&self) -> u8 {
        match self {
            Bound::Outside => 0,
            Bound::Unknown(_) => 1,
            Bound::Module(_) | Bound::Item(_) => 2,
        }
    }
}

/// What a name means in a module, in each namespace a path can name:
/// modules share theirs with types, and functions, constants, and statics
/// have their own, so a module and a function can share a name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Names {
    types: Option<Bound>,
    values: Option<Bound>,
}

impl Names {
    /// `bound` in both namespaces: a binding of a kind the model cannot
    /// tell.
    fn both(bound: Bound) -> Self {
        Names {
            types: Some(bound.clone()),
            values: Some(bound),
        }
    }

    fn outside() -> Self {
        Names::both(Bound::Outside)
    }

    fn is_empty(&self) -> bool {
        self.types.is_none() && self.values.is_none()
    }

    /// The binding a path that ends here means.
    fn meaning(self, prefer: Prefer) -> Option<Bound> {
        match prefer {
            Prefer::Module => self.types.or(self.values),
            Prefer::Item => self.values.or(self.types),
        }
    }
}

/// How many import and glob hops a lookup has taken, and how many
/// imports the whole resolution has followed.
#[derive(Debug, Clone, Copy)]
struct Hops<'a> {
    imports: usize,
    globs: usize,
    follows: &'a Cell<usize>,
}

/// What a path is, which decides what its first segment, when bare, can
/// name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Start<'a> {
    /// A path in code.
    Code,
    /// The path of an import of the alias, which cannot name an import of
    /// it whose path starts with it: `use tool::tool;`, `use tool::{self,
    /// tool};`, and `extern crate dep;` start at the crate, while `use
    /// emit::emit;` beside `use dep::emit::{self};` starts at the module.
    Import(&'a str),
    /// The path of a glob, which names a module. Its first segment may
    /// name what another glob brings in, as long as that glob's own path
    /// does not.
    Glob,
    /// The path of a glob read to see what it brings in for another
    /// glob's path: its first segment does not look at globs, which
    /// bounds the search.
    GlobInGlob,
}

/// The namespaces a lookup needs filled: a segment with more after it
/// and a glob's path need only the one modules share.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Need {
    Types,
    Both,
}

/// Whether code in `from` sees what `here` keeps private: code in `here`
/// or in a module inside it.
fn sees(from: &Location, target: &TargetKey, here: &[String]) -> bool {
    from.target == *target && from.module.starts_with(here)
}

/// One namespace's binding from a module's own definition and its own
/// import of a name. An import that names something in the model wins:
/// it stands beside a definition only when `#[cfg]` switches between the
/// two. One that leaves the model beside a definition names something
/// in another namespace, so the definition wins.
fn own(defined: Option<Bound>, imported: Option<Bound>) -> Option<Bound> {
    match (defined, imported) {
        (_, Some(b @ (Bound::Module(_) | Bound::Item(_)))) => Some(b),
        (Some(d), _) => Some(d),
        (None, imported) => imported,
    }
}

/// What `name` means in the module at `at`, for code in `from`: what the
/// module defines and imports, then, for a namespace those leave empty,
/// what its globs bring in.
fn lookup(
    tree: &ResolveTree,
    at: &Location,
    name: &str,
    from: &Location,
    hops: Hops<'_>,
    need: Need,
) -> Names {
    let Some(node) = tree.module(at) else {
        return Names::default();
    };
    let mut names = own_names(tree, node, at, name, None, from, hops);
    fill_from_globs(
        tree,
        node,
        at,
        name,
        from,
        hops,
        need,
        Start::Glob,
        &mut names,
    );
    names
}

/// What `name` means in `node`, the module at `at`, by its own
/// definitions and imports alone, leaving out, where `name` is `skip`,
/// its imports whose paths start with it.
fn own_names(
    tree: &ResolveTree,
    node: &ResolveModule,
    at: &Location,
    name: &str,
    skip: Option<&str>,
    from: &Location,
    hops: Hops<'_>,
) -> Names {
    let visible = |restricted: &BTreeMap<String, ModulePath>| {
        restricted
            .get(name)
            .is_none_or(|scope| sees(from, &at.target, scope))
    };
    let types_visible = visible(&node.restricted_types);
    let defined = |set: &BTreeSet<String>, visible: bool| {
        (visible && set.contains(name)).then(|| {
            Bound::Item(Resolved {
                module: at.clone(),
                item: Some(name.to_string()),
            })
        })
    };
    let child = (types_visible && node.children.contains(name)).then(|| {
        Bound::Module(Location {
            target: at.target.clone(),
            module: [at.module.as_slice(), &[name.to_string()]].concat(),
        })
    });
    let private_seen = sees(from, &at.target, &at.module);
    let usable = |import: &&Import| {
        (import.reexport || private_seen) && !(skip == Some(name) && import.starts_with(name))
    };
    let named = node
        .imports
        .get(name)
        .filter(usable)
        .map(|import| follow(tree, at, name, import, hops))
        .unwrap_or_default();
    let module_alone = node
        .module_imports
        .get(name)
        .filter(usable)
        .and_then(|import| follow(tree, at, name, import, hops).types);
    // Only `#[cfg]` lets both bind the namespace modules share: the one
    // that says more wins, and the later of two that say as much.
    let types = match (module_alone, named.types) {
        (Some(module), Some(other)) => {
            let (earlier, later) = if node.module_imports_later.contains(name) {
                (other, module)
            } else {
                (module, other)
            };
            Some(if earlier.rank() > later.rank() {
                earlier
            } else {
                later
            })
        }
        (module, other) => module.or(other),
    };
    let imported = Names {
        types,
        values: named.values,
    };
    Names {
        types: own(
            child.or_else(|| defined(&node.types, types_visible)),
            imported.types,
        ),
        values: own(
            defined(&node.values, visible(&node.restricted_values)),
            imported.values,
        ),
    }
}

/// What `import` of `alias`, written in `at`, names.
fn follow(tree: &ResolveTree, at: &Location, alias: &str, import: &Import, hops: Hops) -> Names {
    if hops.imports >= MAX_REEXPORT_HOPS || hops.follows.get() >= MAX_FOLLOWS {
        return Names::outside();
    }
    hops.follows.set(hops.follows.get() + 1);
    let hops = Hops {
        imports: hops.imports + 1,
        ..hops
    };
    path_names(tree, at, &import.path, Start::Import(alias), hops)
}

/// Fill each namespace `names` leaves empty, of those `need` asks for,
/// from the globs of `node`, the module at `at`, that code in `from`
/// sees. The first glob that brings in something in the model wins. A
/// glob whose name leaves the model in both namespaces brings in
/// something of a kind the model cannot tell, so it counts only when no
/// glob brings in anything in the model.
#[allow(clippy::too_many_arguments)]
fn fill_from_globs(
    tree: &ResolveTree,
    node: &ResolveModule,
    at: &Location,
    name: &str,
    from: &Location,
    hops: Hops<'_>,
    need: Need,
    glob_start: Start,
    names: &mut Names,
) {
    let filled = match need {
        Need::Types => names.types.is_some(),
        Need::Both => names.types.is_some() && names.values.is_some(),
    };
    if filled || hops.globs >= MAX_GLOB_DEPTH {
        return;
    }
    let hops = Hops {
        globs: hops.globs + 1,
        ..hops
    };
    let mut found = Names::default();
    let mut unknown = false;
    for (glob, is_pub) in &node.globs {
        if !(*is_pub || sees(from, &at.target, &at.module)) {
            continue;
        }
        let Some(Bound::Module(provider)) = path_names(tree, at, glob, glob_start, hops).types
        else {
            continue;
        };
        let provided = lookup(tree, &provider, name, at, hops, need);
        if provided == Names::outside() {
            unknown = true;
            continue;
        }
        for (slot, new) in [
            (&mut found.types, provided.types),
            (&mut found.values, provided.values),
        ] {
            if let Some(new) = new
                && slot
                    .as_ref()
                    .is_none_or(|old| !old.in_model() && new.in_model())
            {
                *slot = Some(new);
            }
        }
    }
    // Beside a binding in the model, what such a glob brings in is in
    // the other namespace, as for an import that leaves the model.
    let bound_here = [&names.types, &names.values]
        .into_iter()
        .flatten()
        .any(Bound::in_model);
    if unknown && found.is_empty() && !bound_here {
        found = Names::outside();
    }
    names.types = names.types.take().or(found.types);
    names.values = names.values.take().or(found.values);
}

/// What a bare name means in `from`, where the path that starts with it
/// is written: as `lookup` reads it, except that anything else `from`
/// defines (a macro, or an item inside a function body) comes before its
/// globs, and a crate name `from` may use fills the namespace modules
/// share when nothing else does.
fn bare(
    tree: &ResolveTree,
    from: &Location,
    name: &str,
    start: Start,
    hops: Hops<'_>,
    need: Need,
) -> Names {
    let Some(node) = tree.module(from) else {
        return Names::default();
    };
    let skip = match start {
        Start::Import(alias) => Some(alias),
        Start::Code | Start::Glob | Start::GlobInGlob => None,
    };
    let mut names = own_names(tree, node, from, name, skip, from, hops);
    if node.defines.contains(name) && !node.types.contains(name) && !node.values.contains(name) {
        // A macro or an item inside a function body, whose namespace
        // `visit` does not record: it fills both.
        let local = Names::both(Bound::Item(Resolved {
            module: from.clone(),
            item: Some(name.to_string()),
        }));
        names.types = names.types.take().or(local.types);
        names.values = names.values.take().or(local.values);
    }
    let glob_start = match start {
        Start::Code | Start::Import(_) => Some(Start::Glob),
        Start::Glob => Some(Start::GlobInGlob),
        Start::GlobInGlob => None,
    };
    if let Some(glob_start) = glob_start {
        fill_from_globs(
            tree, node, from, name, from, hops, need, glob_start, &mut names,
        );
    }
    if names.types.is_none()
        && let Some(key) = tree.extern_crate(&from.target, name)
    {
        names.types = Some(Bound::Module(Location {
            target: key.clone(),
            module: vec![],
        }));
    }
    names
}

/// What a path written in `from` names: what its last segment means in
/// both namespaces, or the one binding a segment before the last stops
/// on.
fn path_names(
    tree: &ResolveTree,
    from: &Location,
    path: &RawPath,
    start: Start,
    hops: Hops<'_>,
) -> Names {
    let need_at_last = match start {
        Start::Glob | Start::GlobInGlob => Need::Types,
        Start::Code | Start::Import(_) => Need::Both,
    };
    let need = |last: bool| if last { need_at_last } else { Need::Types };
    let segs = &path.segments;
    let (mut at, rest) = match &path.anchor {
        Anchor::Crate => (
            Location {
                target: from.target.clone(),
                module: vec![],
            },
            segs.as_slice(),
        ),
        Anchor::SelfMod => (from.clone(), segs.as_slice()),
        Anchor::Super(n) => {
            let Some(depth) = from.module.len().checked_sub(*n) else {
                return Names::outside();
            };
            (
                Location {
                    target: from.target.clone(),
                    module: from.module[..depth].to_vec(),
                },
                segs.as_slice(),
            )
        }
        Anchor::Extern => {
            let Some(key) = segs
                .first()
                .and_then(|s| tree.extern_crate(&from.target, s))
            else {
                return Names::outside();
            };
            (
                Location {
                    target: key.clone(),
                    module: vec![],
                },
                &segs[1..],
            )
        }
        Anchor::Bare => {
            let Some(first) = segs.first() else {
                return Names::outside();
            };
            let names = bare(tree, from, first, start, hops, need(segs.len() == 1));
            if names.is_empty() {
                return Names::outside();
            }
            if segs.len() == 1 {
                return names;
            }
            match descend(names) {
                Step::Into(module) => (module, &segs[1..]),
                Step::Stop(names) => return names,
            }
        }
    };
    for (k, name) in rest.iter().enumerate() {
        let last = k + 1 == rest.len();
        let names = lookup(tree, &at, name, from, hops, need(last));
        if names.is_empty() {
            // The lenient stop: attributed to the module reached, in both
            // namespaces, since nothing says which the name is in.
            return Names::both(Bound::Unknown(Resolved {
                module: at,
                item: Some(name.clone()),
            }));
        }
        if last {
            return names;
        }
        match descend(names) {
            Step::Into(module) => at = module,
            Step::Stop(names) => return names,
        }
    }
    Names {
        types: Some(Bound::Module(at)),
        values: None,
    }
}

/// The module a segment with more after it goes into, or, when it names
/// no module, what the path names: the item it names (`Type::method`
/// names `Type`), or something outside the model.
fn descend(names: Names) -> Step {
    match names.meaning(Prefer::Module) {
        Some(Bound::Module(module)) => Step::Into(module),
        Some(item @ (Bound::Item(_) | Bound::Unknown(_))) => Step::Stop(Names {
            types: None,
            values: Some(item),
        }),
        _ => Step::Stop(Names::outside()),
    }
}

enum Step {
    Into(Location),
    Stop(Names),
}

fn to_resolved(bound: Bound) -> Option<Resolved> {
    match bound {
        Bound::Module(module) => Some(Resolved { module, item: None }),
        Bound::Item(resolved) | Bound::Unknown(resolved) => Some(resolved),
        Bound::Outside => None,
    }
}

fn code_path_names(tree: &ResolveTree, from: &Location, path: &RawPath) -> Names {
    let follows = Cell::new(0);
    let hops = Hops {
        imports: 0,
        globs: 0,
        follows: &follows,
    };
    path_names(tree, from, path, Start::Code, hops)
}

/// The module and item a path written in `from` names.
pub fn resolve(tree: &ResolveTree, from: &Location, path: &RawPath) -> Option<Resolved> {
    to_resolved(code_path_names(tree, from, path).meaning(Prefer::Item)?)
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
    let names = code_path_names(tree, from, path);
    let module = to_resolved(names.clone().meaning(Prefer::Module)?)?;
    match names.meaning(Prefer::Item).and_then(to_resolved) {
        Some(item) if item.module != module.module => Some(Imported::Both { module, item }),
        _ => Some(Imported::One(module)),
    }
}

#[cfg(test)]
impl ResolveModule {
    /// Define a function, as `visit` records a `pub` one.
    pub(crate) fn define(&mut self, name: &str) {
        self.defines.insert(name.to_string());
        self.values.insert(name.to_string());
    }

    /// Define a type, as `visit` records a `pub` one.
    pub(crate) fn define_type(&mut self, name: &str) {
        self.defines.insert(name.to_string());
        self.types.insert(name.to_string());
    }

    /// Import `path` as `alias`, as a private `use` does.
    pub(crate) fn import(&mut self, alias: &str, path: RawPath) {
        self.module_imports_later.remove(alias);
        self.imports.insert(
            alias.to_string(),
            Import {
                path,
                reexport: false,
            },
        );
    }

    /// Import `path` as `alias`, as a `pub use` does.
    pub(crate) fn reexport(&mut self, alias: &str, path: RawPath) {
        self.module_imports_later.remove(alias);
        self.imports.insert(
            alias.to_string(),
            Import {
                path,
                reexport: true,
            },
        );
    }

    /// Import the module at `path` alone as `alias`, as a private `use
    /// path::{self}` does.
    pub(crate) fn import_module(&mut self, alias: &str, path: RawPath) {
        self.module_imports_later.insert(alias.to_string());
        self.module_imports.insert(
            alias.to_string(),
            Import {
                path,
                reexport: false,
            },
        );
    }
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
        root.reexport("Page", p("protocol::Page"));
        let protocol = t.module_mut(&app, &m("protocol"));
        protocol.reexport("Page", p("page::Page"));
        protocol.reexport("PageFrame", p("page::Frame"));
        let page = t.module_mut(&app, &m("protocol.page"));
        page.define("Page");
        page.define("Frame");
        let consumer = t.module_mut(&app, &m("consumer"));
        consumer.import("Page", p("crate::Page"));
        consumer.import("protocol", p("crate::protocol"));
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
        t.module_mut(&app, &m("a.inner")).define("Thing");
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
        inner.reexport("Thing", p("crate::deep::Thing"));
        t.module_mut(&app, &m("deep")).define("Thing");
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
        t.module_mut(&app, &m("a.inner.sub")).define("X");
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
        t.module_mut(&app, &m("deep")).define("Thing");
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
        t.module_mut(&app, &m("x")).define("Thing");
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
            node.reexport("X", p(&format!("crate::m{}::X", i + 1)));
        }
        t.module_mut(&app, &m(&format!("m{hops}"))).define("X");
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
        t.module_mut(&app, &m(&format!("g{depth}"))).define("Thing");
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
        t.module_mut(&app, &m("a")).define("Thing");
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
        a.reexport("X", p("crate::b::X"));
        let b = t.module_mut(&app, &m("b"));
        b.reexport("X", p("crate::a::X"));
        assert_eq!(resolved(&t, &at("app", ""), "crate::a::X"), None);
    }

    #[test]
    fn a_private_import_is_followed_from_inside_its_module_and_stops_from_outside() {
        let mut t = ResolveTree::default();
        let app = TargetKey::main("app");
        t.add_target(app.clone());
        t.module_mut(&app, &m("a")).import("Y", p("crate::x::Y"));
        t.module_mut(&app, &m("a.b"));
        t.module_mut(&app, &m("x")).define("Y");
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
        root.import("p", p("crate::protocol"));
        root.import("q", p("p::page"));
        t.module_mut(&app, &m("protocol.page")).define("Page");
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
        t.module_mut(&app, &[]).import("p", p("p::x"));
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
        t.module_mut(&tests, &m("common")).define("Server");
        t.module_mut(&lib, &m("api")).define("Api");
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
        t.module_mut(&other, &[]).define("X");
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
        root.reexport("x", p("inner::x"));
        root.reexport("emit", p("emit::emit"));
        t.module_mut(&app, &m("inner")).define("x");
        t.module_mut(&app, &m("x")).define("thing");
        t.module_mut(&app, &m("emit")).define("emit");
        t
    }

    /// `app` with `a` importing `crate::f::x` privately beside its child
    /// module `a.x`, and `f` defining `x`.
    fn private_import_beside_a_child_module() -> ResolveTree {
        let mut t = ResolveTree::default();
        let app = TargetKey::main("app");
        t.add_target(app.clone());
        t.module_mut(&app, &m("a")).import("x", p("crate::f::x"));
        t.module_mut(&app, &m("a.x"));
        t.module_mut(&app, &m("f")).define("x");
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
        define_item(&mut t, "", "x");
        t.module_mut(&app, &m("x"));
        assert_eq!(
            resolved(&t, &at("app", ""), "crate::x"),
            Some(("app".into(), "".into(), Some("x".into())))
        );
    }

    #[test]
    fn a_last_segment_naming_a_module_and_a_defined_item_no_path_can_name_is_the_module() {
        // A macro, or an item inside a function body: `defines` holds it,
        // neither `types` nor `values` does.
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
        root.reexport("spawn", p("std::mem::drop"));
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
        root.define("inner");
        root.globs.push((p("inner"), true));
        t.module_mut(&app, &m("inner")).define("Thing");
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
        root.import("inner", p("crate::f::inner"));
        root.globs.push((p("inner"), true));
        t.module_mut(&app, &m("f")).define("inner");
        t.module_mut(&app, &m("inner")).define("Thing");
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
            .import("backend", p("crate::fallback"));
        t.module_mut(&app, &m("switch.backend"));
        t.module_mut(&app, &m("fallback")).define("go");
        assert_eq!(
            resolved(&t, &at("app", "switch"), "backend::go"),
            Some(("app".into(), "fallback".into(), Some("go".into())))
        );
    }

    /// `app` with `a`, which has a child module `x` and globs `crate::p`
    /// (`pub` as given), and `p`, empty: each test gives `p` what its
    /// glob brings in.
    fn glob_beside_a_child_module_with(is_pub: bool) -> ResolveTree {
        let mut t = ResolveTree::default();
        let app = TargetKey::main("app");
        t.add_target(app.clone());
        t.module_mut(&app, &m("a"))
            .globs
            .push((p("crate::p"), is_pub));
        t.module_mut(&app, &m("a.x"));
        t.module_mut(&app, &m("p"));
        t
    }

    fn glob_beside_a_child_module() -> ResolveTree {
        glob_beside_a_child_module_with(true)
    }

    fn private_glob_beside_a_child_module() -> ResolveTree {
        glob_beside_a_child_module_with(false)
    }

    fn define_item(t: &mut ResolveTree, module: &str, name: &str) {
        t.module_mut(&TargetKey::main("app"), &m(module))
            .define(name);
    }

    #[test]
    fn a_last_segment_naming_a_module_and_a_value_a_glob_brings_in_is_the_value() {
        let mut t = glob_beside_a_child_module();
        define_item(&mut t, "p", "x");
        assert_eq!(
            resolved(&t, &at("app", ""), "crate::a::x"),
            Some(("app".into(), "p".into(), Some("x".into())))
        );
    }

    #[test]
    fn a_bare_name_naming_a_child_module_and_a_value_a_private_glob_brings_in_is_the_value() {
        let mut t = private_glob_beside_a_child_module();
        define_item(&mut t, "p", "x");
        assert_eq!(
            resolved(&t, &at("app", "a"), "x"),
            Some(("app".into(), "p".into(), Some("x".into())))
        );
    }

    #[test]
    fn a_segment_before_the_last_naming_a_module_and_a_value_a_glob_brings_in_is_the_module() {
        let mut t = glob_beside_a_child_module();
        define_item(&mut t, "p", "x");
        assert_eq!(
            resolved(&t, &at("app", ""), "crate::a::x::thing"),
            Some(("app".into(), "a.x".into(), Some("thing".into())))
        );
    }

    #[test]
    fn a_value_a_second_glob_brings_in_outranks_a_child_module_of_the_same_name() {
        let mut t = glob_beside_a_child_module();
        t.module_mut(&TargetKey::main("app"), &m("p"))
            .globs
            .push((p("crate::q"), true));
        define_item(&mut t, "q", "x");
        assert_eq!(
            resolved(&t, &at("app", ""), "crate::a::x"),
            Some(("app".into(), "q".into(), Some("x".into())))
        );
    }

    #[test]
    fn a_function_a_glob_reexports_outranks_a_child_module_of_the_same_name() {
        let mut t = glob_beside_a_child_module();
        let provider = t.module_mut(&TargetKey::main("app"), &m("p"));
        provider.reexport("x", p("crate::f::x"));
        define_item(&mut t, "f", "x");
        assert_eq!(
            resolved(&t, &at("app", ""), "crate::a::x"),
            Some(("app".into(), "f".into(), Some("x".into())))
        );
    }

    #[test]
    fn a_module_a_glob_brings_in_does_not_outrank_a_child_module_of_the_same_name() {
        let mut t = glob_beside_a_child_module();
        t.module_mut(&TargetKey::main("app"), &m("p.x"));
        assert_eq!(
            resolved(&t, &at("app", ""), "crate::a::x"),
            Some(("app".into(), "a.x".into(), None))
        );
    }

    #[test]
    fn a_module_a_glob_reexports_does_not_outrank_a_child_module_of_the_same_name() {
        let mut t = glob_beside_a_child_module();
        let app = TargetKey::main("app");
        let provider = t.module_mut(&app, &m("p"));
        provider.reexport("x", p("crate::elsewhere"));
        t.module_mut(&app, &m("elsewhere"));
        assert_eq!(
            resolved(&t, &at("app", ""), "crate::a::x"),
            Some(("app".into(), "a.x".into(), None))
        );
    }

    #[test]
    fn a_macro_a_glob_provider_defines_does_not_outrank_a_child_module() {
        // `defines` holds a macro; neither `types` nor `values` does.
        let mut t = glob_beside_a_child_module();
        t.module_mut(&TargetKey::main("app"), &m("p"))
            .defines
            .insert("x".into());
        assert_eq!(
            resolved(&t, &at("app", ""), "crate::a::x"),
            Some(("app".into(), "a.x".into(), None))
        );
    }

    #[test]
    fn a_private_import_in_a_glob_provider_does_not_outrank_a_child_module() {
        let mut t = glob_beside_a_child_module();
        t.module_mut(&TargetKey::main("app"), &m("p"))
            .import("x", p("crate::f::x"));
        define_item(&mut t, "f", "x");
        assert_eq!(
            resolved(&t, &at("app", ""), "crate::a::x"),
            Some(("app".into(), "a.x".into(), None))
        );
    }

    #[test]
    fn a_module_a_second_glob_brings_in_does_not_outrank_a_child_module() {
        let mut t = glob_beside_a_child_module();
        let app = TargetKey::main("app");
        t.module_mut(&app, &m("p"))
            .globs
            .push((p("crate::q"), true));
        t.module_mut(&app, &m("q.x"));
        assert_eq!(
            resolved(&t, &at("app", ""), "crate::a::x"),
            Some(("app".into(), "a.x".into(), None))
        );
    }

    #[test]
    fn a_macro_in_a_module_does_not_hide_a_value_its_glob_brings_in_from_a_path_into_it() {
        let mut t = glob_beside_a_child_module();
        t.module_mut(&TargetKey::main("app"), &m("a"))
            .defines
            .insert("x".into());
        define_item(&mut t, "p", "x");
        assert_eq!(
            resolved(&t, &at("app", ""), "crate::a::x"),
            Some(("app".into(), "p".into(), Some("x".into())))
        );
    }

    /// `app` with `a` globbing `crate::p` and then `crate::q`.
    fn two_globs() -> ResolveTree {
        let mut t = ResolveTree::default();
        let app = TargetKey::main("app");
        t.add_target(app.clone());
        let a = t.module_mut(&app, &m("a"));
        a.globs.push((p("crate::p"), true));
        a.globs.push((p("crate::q"), true));
        t.module_mut(&app, &m("p"));
        t.module_mut(&app, &m("q"));
        t
    }

    #[test]
    fn a_value_two_globs_bring_in_from_inside_the_model_is_the_first_glob_s() {
        let mut t = two_globs();
        define_item(&mut t, "p", "x");
        define_item(&mut t, "q", "x");
        assert_eq!(
            resolved(&t, &at("app", ""), "crate::a::x"),
            Some(("app".into(), "p".into(), Some("x".into())))
        );
    }

    #[test]
    fn a_value_a_later_glob_brings_in_from_inside_the_model_outranks_one_an_earlier_brings_in_from_outside()
     {
        let mut t = two_globs();
        let p_mod = t.module_mut(&TargetKey::main("app"), &m("p"));
        p_mod.define_type("x");
        p_mod.reexport("x", p("std::x"));
        define_item(&mut t, "q", "x");
        assert_eq!(
            resolved(&t, &at("app", ""), "crate::a::x"),
            Some(("app".into(), "q".into(), Some("x".into())))
        );
    }

    #[test]
    fn a_path_through_a_name_the_module_defines_as_a_function_is_the_module_a_glob_brings_in() {
        let mut t = ResolveTree::default();
        let app = TargetKey::main("app");
        t.add_target(app.clone());
        t.module_mut(&app, &m("d.helpers"));
        let b = t.module_mut(&app, &m("b"));
        b.define("helpers");
        b.globs.push((p("crate::d"), false));
        assert_eq!(
            resolved(&t, &at("app", "b"), "helpers::run"),
            Some(("app".into(), "d.helpers".into(), Some("run".into())))
        );
    }

    #[test]
    fn a_path_through_a_crate_name_the_module_imports_a_function_by_enters_the_crate() {
        let mut t = ResolveTree::default();
        let app = TargetKey::main("app");
        let tool = TargetKey::main("tool");
        t.add_target(app.clone());
        t.add_target(tool.clone());
        t.add_extern(&app, "tool", tool.clone());
        t.module_mut(&tool, &[]).define("tool");
        t.module_mut(&tool, &m("sub")).define("run");
        t.module_mut(&app, &[]).import("tool", p("tool::tool"));
        assert_eq!(
            resolved(&t, &at("app", ""), "tool::sub::run"),
            Some(("tool".into(), "sub".into(), Some("run".into())))
        );
    }

    #[test]
    fn a_glob_s_path_may_start_with_a_module_another_glob_brings_in() {
        let mut t = ResolveTree::default();
        let app = TargetKey::main("app");
        t.add_target(app.clone());
        t.module_mut(&app, &m("a.fixtures")).define("make_server");
        let c = t.module_mut(&app, &m("a.c"));
        c.globs.push((p("super"), false));
        c.globs.push((p("fixtures"), false));
        assert_eq!(
            resolved(&t, &at("app", "a.c"), "make_server"),
            Some((
                "app".into(),
                "a.fixtures".into(),
                Some("make_server".into())
            ))
        );
    }

    #[test]
    fn a_glob_s_path_may_start_with_a_module_a_glob_of_a_crate_brings_in() {
        let mut t = ResolveTree::default();
        let app = TargetKey::main("app");
        let dep = TargetKey::main("dep");
        t.add_target(app.clone());
        t.add_target(dep.clone());
        t.add_extern(&app, "dep", dep.clone());
        t.module_mut(&dep, &m("sub")).define("run");
        let root = t.module_mut(&app, &[]);
        root.globs.push((p("sub"), false));
        root.globs.push((p("dep"), false));
        assert_eq!(
            resolved(&t, &at("app", ""), "run"),
            Some(("dep".into(), "sub".into(), Some("run".into())))
        );
    }

    #[test]
    fn an_import_of_a_name_the_model_cannot_see_outranks_a_type_a_glob_brings_in() {
        let mut t = ResolveTree::default();
        let app = TargetKey::main("app");
        t.add_target(app.clone());
        t.module_mut(&app, &[]).define_type("Thing");
        t.module_mut(&app, &m("gen"));
        let b = t.module_mut(&app, &m("b"));
        b.import("Thing", p("crate::gen::Thing"));
        b.globs.push((p("super"), false));
        assert_eq!(
            resolved(&t, &at("app", "b"), "Thing::new"),
            Some(("app".into(), "gen".into(), Some("Thing".into())))
        );
    }

    #[test]
    fn a_private_module_a_glob_of_a_crate_names_does_not_hide_a_crate_of_the_same_name() {
        let mut t = ResolveTree::default();
        let app = TargetKey::main("app");
        let dep = TargetKey::main("dep");
        let config = TargetKey::main("config");
        for key in [&app, &dep, &config] {
            t.add_target(key.clone());
        }
        t.add_extern(&app, "dep", dep.clone());
        t.add_extern(&app, "config", config.clone());
        t.module_mut(&dep, &m("config"));
        t.module_mut(&dep, &[])
            .restricted_types
            .insert("config".into(), vec![]);
        t.module_mut(&config, &[]).define("load");
        t.module_mut(&app, &[]).globs.push((p("dep"), false));
        assert_eq!(
            resolved(&t, &at("app", ""), "config::load"),
            Some(("config".into(), "".into(), Some("load".into())))
        );
    }

    #[test]
    fn a_private_type_leaves_a_public_function_of_the_same_name_seen() {
        let mut t = glob_beside_a_child_module();
        let p_mod = t.module_mut(&TargetKey::main("app"), &m("p"));
        p_mod.define_type("x");
        p_mod.restricted_types.insert("x".into(), m("p"));
        p_mod.define("x");
        assert_eq!(
            resolved(&t, &at("app", ""), "crate::a::x"),
            Some(("app".into(), "p".into(), Some("x".into())))
        );
    }

    /// `app` whose `m` globs `crate::prelude`, which re-exports `x` from
    /// outside the model.
    fn a_glob_of_a_name_from_outside_the_model() -> ResolveTree {
        let mut t = ResolveTree::default();
        let app = TargetKey::main("app");
        t.add_target(app.clone());
        let prelude = t.module_mut(&app, &m("prelude"));
        prelude.reexport("x", p("anyhow::x"));
        t.module_mut(&app, &m("m"))
            .globs
            .push((p("crate::prelude"), true));
        t
    }

    #[test]
    fn a_type_the_module_defines_outranks_a_name_its_glob_brings_in_from_outside_the_model() {
        let mut t = a_glob_of_a_name_from_outside_the_model();
        t.module_mut(&TargetKey::main("app"), &m("m"))
            .define_type("x");
        assert_eq!(
            resolved(&t, &at("app", ""), "crate::m::x"),
            Some(("app".into(), "m".into(), Some("x".into())))
        );
    }

    #[test]
    fn a_use_of_a_function_the_module_defines_beside_a_glob_of_a_name_from_outside_the_model_is_the_function()
     {
        let mut t = a_glob_of_a_name_from_outside_the_model();
        define_item(&mut t, "m", "x");
        assert_eq!(
            resolve_use(&t, &at("app", ""), &p("crate::m::x")),
            Some(Imported::One(Resolved {
                module: at("app", "m"),
                item: Some("x".into()),
            }))
        );
    }

    #[test]
    fn a_value_restricted_to_its_crate_is_seen_through_a_glob_anywhere_in_the_crate() {
        let mut t = glob_beside_a_child_module();
        define_item(&mut t, "p", "x");
        t.module_mut(&TargetKey::main("app"), &m("p"))
            .restricted_values
            .insert("x".into(), vec![]);
        assert_eq!(
            resolved(&t, &at("app", ""), "crate::a::x"),
            Some(("app".into(), "p".into(), Some("x".into())))
        );
    }

    #[test]
    fn a_child_module_outranks_an_import_of_a_name_the_model_cannot_see() {
        let mut t = ResolveTree::default();
        let app = TargetKey::main("app");
        t.add_target(app.clone());
        t.module_mut(&app, &m("macros"));
        t.module_mut(&app, &m("a.x"));
        t.module_mut(&app, &m("a"))
            .import("x", p("crate::macros::x"));
        assert_eq!(
            resolved(&t, &at("app", "a"), "x::thing"),
            Some(("app".into(), "a.x".into(), Some("thing".into())))
        );
    }

    #[test]
    fn an_import_of_a_module_alone_leaves_a_value_a_glob_brings_in() {
        let mut t = ResolveTree::default();
        let app = TargetKey::main("app");
        t.add_target(app.clone());
        t.module_mut(&app, &m("d.x"));
        t.module_mut(&app, &m("d")).define("x");
        t.module_mut(&app, &m("f")).define("x");
        let b = t.module_mut(&app, &m("b"));
        b.import_module("x", p("crate::d::x"));
        b.globs.push((p("crate::f"), false));
        assert_eq!(
            resolved(&t, &at("app", "b"), "x"),
            Some(("app".into(), "f".into(), Some("x".into())))
        );
    }

    #[test]
    fn a_path_through_an_import_of_a_module_alone_lands_on_it_beside_an_import_the_model_cannot_place()
     {
        let mut t = ResolveTree::default();
        let app = TargetKey::main("app");
        t.add_target(app.clone());
        t.module_mut(&app, &m("d"));
        t.module_mut(&app, &m("x")).define("thing");
        let b = t.module_mut(&app, &m("b"));
        b.import_module("x", p("crate::x"));
        b.import("x", p("crate::d::x"));
        assert_eq!(
            resolved(&t, &at("app", "b"), "x::thing"),
            Some(("app".into(), "x".into(), Some("thing".into())))
        );
    }

    #[test]
    fn an_import_whose_path_starts_with_a_module_alone_import_of_its_name_lands_in_that_module() {
        let mut t = ResolveTree::default();
        let app = TargetKey::main("app");
        let dep = TargetKey::main("dep");
        t.add_target(app.clone());
        t.add_target(dep.clone());
        t.add_extern(&app, "dep", dep.clone());
        t.module_mut(&dep, &m("emit")).define("emit");
        let b = t.module_mut(&app, &m("b"));
        b.import_module("emit", p("dep::emit"));
        b.import("emit", p("emit::emit"));
        assert_eq!(
            resolved(&t, &at("app", "b"), "emit"),
            Some(("dep".into(), "emit".into(), Some("emit".into())))
        );
    }

    #[test]
    fn of_two_imports_of_a_type_the_later_wins_when_the_earlier_leaves_the_model() {
        let mut t = ResolveTree::default();
        let app = TargetKey::main("app");
        t.add_target(app.clone());
        t.module_mut(&app, &m("real")).define_type("Config");
        let a = t.module_mut(&app, &m("a"));
        a.import("Config", p("ext::Config"));
        a.import("Config", p("crate::real::Config"));
        assert_eq!(
            resolved(&t, &at("app", "a"), "Config"),
            Some(("app".into(), "real".into(), Some("Config".into())))
        );
    }

    #[test]
    fn an_import_whose_path_starts_with_its_name_starts_at_the_crate_after_another_import_of_it() {
        let mut t = ResolveTree::default();
        let app = TargetKey::main("app");
        let tool = TargetKey::main("tool");
        t.add_target(app.clone());
        t.add_target(tool.clone());
        t.add_extern(&app, "tool", tool.clone());
        t.module_mut(&tool, &[]).define("tool");
        t.module_mut(&app, &m("shim"));
        let b = t.module_mut(&app, &m("b"));
        b.import("tool", p("crate::shim"));
        b.import("tool", p("tool::tool"));
        assert_eq!(
            resolved(&t, &at("app", "b"), "tool"),
            Some(("tool".into(), "".into(), Some("tool".into())))
        );
    }

    #[test]
    fn a_repeated_import_counts_as_the_latest() {
        let mut t = ResolveTree::default();
        let app = TargetKey::main("app");
        t.add_target(app.clone());
        t.module_mut(&app, &m("c")).define_type("Error");
        t.module_mut(&app, &m("d")).define_type("Error");
        let b = t.module_mut(&app, &m("b"));
        b.import("Error", p("crate::c::Error"));
        b.import("Error", p("crate::d::Error"));
        b.import("Error", p("crate::c::Error"));
        assert_eq!(
            resolved(&t, &at("app", "b"), "Error"),
            Some(("app".into(), "c".into(), Some("Error".into())))
        );
    }

    #[test]
    fn a_path_through_a_child_beside_two_imports_of_its_name_through_it_lands_on_the_child() {
        let mut t = ResolveTree::default();
        let app = TargetKey::main("app");
        t.add_target(app.clone());
        t.module_mut(&app, &m("parse")).define_type("Thing");
        t.module_mut(&app, &m("parse.fast")).define("parse");
        t.module_mut(&app, &m("parse.slow")).define("parse");
        let root = t.module_mut(&app, &[]);
        root.reexport("parse", p("crate::parse::fast::parse"));
        root.reexport("parse", p("crate::parse::slow::parse"));
        assert_eq!(
            resolved(&t, &at("app", ""), "crate::parse::Thing"),
            Some(("app".into(), "parse".into(), Some("Thing".into())))
        );
    }

    #[test]
    fn a_group_importing_a_crate_and_its_function_of_the_same_name_calls_the_function() {
        let mut t = ResolveTree::default();
        let app = TargetKey::main("app");
        let tool = TargetKey::main("tool");
        t.add_target(app.clone());
        t.add_target(tool.clone());
        t.add_extern(&app, "tool", tool.clone());
        t.module_mut(&tool, &[]).define("tool");
        let b = t.module_mut(&app, &m("b"));
        b.import_module("tool", p("tool"));
        b.import("tool", p("tool::tool"));
        assert_eq!(
            resolved(&t, &at("app", "b"), "tool"),
            Some(("tool".into(), "".into(), Some("tool".into())))
        );
    }

    #[test]
    fn of_an_import_of_a_module_alone_and_a_later_import_of_a_module_by_its_name_the_later_wins() {
        let mut t = ResolveTree::default();
        let app = TargetKey::main("app");
        t.add_target(app.clone());
        t.module_mut(&app, &m("c")).define("go");
        t.module_mut(&app, &m("d")).define("go");
        let b = t.module_mut(&app, &m("b"));
        b.import_module("backend", p("crate::c"));
        b.import("backend", p("crate::d"));
        assert_eq!(
            resolved(&t, &at("app", "b"), "backend::go"),
            Some(("app".into(), "d".into(), Some("go".into())))
        );
    }

    #[test]
    fn a_path_through_a_name_takes_a_module_in_the_model_over_a_later_module_alone_import_outside_it()
     {
        let mut t = ResolveTree::default();
        let app = TargetKey::main("app");
        t.add_target(app.clone());
        t.module_mut(&app, &m("fallback")).define("go");
        let b = t.module_mut(&app, &m("b"));
        b.import("backend", p("crate::fallback"));
        b.import_module("backend", p("ext::backend"));
        assert_eq!(
            resolved(&t, &at("app", "b"), "backend::go"),
            Some(("app".into(), "fallback".into(), Some("go".into())))
        );
    }

    #[test]
    fn a_resolution_gives_up_once_it_has_followed_the_most_imports_it_may() {
        // Each `m{i}` imports `X` twice from `m{i+1}`, so following the
        // name imported from `m0` takes 2^12 follows; the import of the
        // module alone, followed after it, would have resolved the path.
        let mut t = ResolveTree::default();
        let app = TargetKey::main("app");
        t.add_target(app.clone());
        const DEPTH: usize = 11;
        for i in 0..DEPTH {
            let next = p(&format!("crate::m{}::X", i + 1));
            let node = t.module_mut(&app, &m(&format!("m{i}")));
            node.reexport("X", next.clone());
            node.module_imports.insert(
                "X".into(),
                Import {
                    path: next,
                    reexport: true,
                },
            );
        }
        t.module_mut(&app, &m(&format!("m{DEPTH}")))
            .reexport("X", p("ext::X"));
        t.module_mut(&app, &m("target")).define("thing");
        let b = t.module_mut(&app, &m("b"));
        b.import("X", p("crate::m0::X"));
        b.import_module("X", p("crate::target"));
        assert_eq!(resolved(&t, &at("app", "b"), "X::thing"), None);
    }

    #[test]
    fn of_two_imports_of_one_name_into_one_namespace_the_later_wins() {
        // Only `#[cfg]` lets two imports bind one namespace, and the model
        // cannot tell which is built. Earlier releases kept the later one,
        // so a model surveyed by them does not drift.
        let mut t = ResolveTree::default();
        let app = TargetKey::main("app");
        t.add_target(app.clone());
        t.module_mut(&app, &m("c")).define("go");
        t.module_mut(&app, &m("d")).define("go");
        let b = t.module_mut(&app, &m("b"));
        b.import("backend", p("crate::c"));
        b.import("backend", p("crate::d"));
        assert_eq!(
            resolved(&t, &at("app", "b"), "backend::go"),
            Some(("app".into(), "d".into(), Some("go".into())))
        );
    }

    #[test]
    fn a_glob_s_path_does_not_start_with_a_module_a_glob_brings_in_through_another_glob() {
        // A deliberate bound: following globs of globs to any depth makes
        // a module with several globs of crates outside the model take
        // hundreds of times longer. Lift it with a provider cache.
        let mut t = ResolveTree::default();
        let app = TargetKey::main("app");
        t.add_target(app.clone());
        t.module_mut(&app, &m("a.mid.inner")).define("make");
        let c = t.module_mut(&app, &m("a.c"));
        c.globs.push((p("super"), false));
        c.globs.push((p("mid"), false));
        c.globs.push((p("inner"), false));
        assert_eq!(resolved(&t, &at("app", "a.c"), "make"), None);
    }

    /// `app` with `b` globbing `crate::a`, which defines the type `Thing`.
    fn a_glob_of_a_module_defining_thing() -> ResolveTree {
        let mut t = ResolveTree::default();
        let app = TargetKey::main("app");
        t.add_target(app.clone());
        t.module_mut(&app, &m("a")).define_type("Thing");
        t.module_mut(&app, &m("b"))
            .globs
            .push((p("crate::a"), false));
        t
    }

    #[test]
    fn a_path_through_a_name_the_module_defines_in_a_function_body_is_that_name_beside_a_glob() {
        let mut t = a_glob_of_a_module_defining_thing();
        t.module_mut(&TargetKey::main("app"), &m("b"))
            .defines
            .insert("Thing".into());
        assert_eq!(
            resolved(&t, &at("app", "b"), "Thing::new"),
            Some(("app".into(), "b".into(), Some("Thing".into())))
        );
    }

    #[test]
    fn a_path_through_a_name_the_module_imports_and_defines_in_a_function_body_is_the_import() {
        let mut t = a_glob_of_a_module_defining_thing();
        let b = t.module_mut(&TargetKey::main("app"), &m("b"));
        b.globs.clear();
        b.import("Thing", p("crate::a::Thing"));
        b.defines.insert("Thing".into());
        assert_eq!(
            resolved(&t, &at("app", "b"), "Thing::new"),
            Some(("app".into(), "a".into(), Some("Thing".into())))
        );
    }

    /// `app` whose root defines a private `x` beside a child module `x`.
    fn a_private_value_beside_a_child_module() -> ResolveTree {
        let mut t = ResolveTree::default();
        let app = TargetKey::main("app");
        t.add_target(app.clone());
        let root = t.module_mut(&app, &[]);
        root.define("x");
        root.restricted_values.insert("x".into(), vec![]);
        t.module_mut(&app, &m("x"));
        t
    }

    #[test]
    fn a_private_value_is_seen_from_its_own_module() {
        let t = a_private_value_beside_a_child_module();
        assert_eq!(
            resolved(&t, &at("app", ""), "self::x"),
            Some(("app".into(), "".into(), Some("x".into())))
        );
    }

    #[test]
    fn a_private_value_is_not_seen_from_another_target_of_the_same_crate() {
        let mut t = a_private_value_beside_a_child_module();
        let other = TargetKey {
            crate_name: "app".into(),
            role: TargetRole::Bin("other".into()),
        };
        t.add_target(other.clone());
        t.add_extern(&other, "app", TargetKey::main("app"));
        let from = Location {
            target: other,
            module: vec![],
        };
        assert_eq!(
            resolved(&t, &from, "app::x"),
            Some(("app".into(), "x".into(), None))
        );
    }

    #[test]
    fn a_glob_brings_in_what_the_module_writing_it_sees_not_what_the_path_s_writer_sees() {
        let mut t = glob_beside_a_child_module();
        define_item(&mut t, "p", "x");
        t.module_mut(&TargetKey::main("app"), &m("p"))
            .restricted_values
            .insert("x".into(), m("p"));
        t.module_mut(&TargetKey::main("app"), &m("p.c"));
        assert_eq!(
            resolved(&t, &at("app", "p.c"), "crate::a::x"),
            Some(("app".into(), "a.x".into(), None))
        );
    }

    /// `app` with `b` globbing `crate::m`, which has a child module `x`,
    /// and then `crate::f`, which defines the function `x`.
    fn two_globs_bring_in_a_module_and_a_value() -> ResolveTree {
        let mut t = ResolveTree::default();
        let app = TargetKey::main("app");
        t.add_target(app.clone());
        let b = t.module_mut(&app, &m("b"));
        b.globs.push((p("crate::m"), true));
        b.globs.push((p("crate::f"), true));
        t.module_mut(&app, &m("m.x"));
        define_item(&mut t, "f", "x");
        t
    }

    #[test]
    fn a_bare_name_two_globs_bring_in_as_a_module_and_a_value_is_the_value() {
        assert_eq!(
            resolved(
                &two_globs_bring_in_a_module_and_a_value(),
                &at("app", "b"),
                "x"
            ),
            Some(("app".into(), "f".into(), Some("x".into())))
        );
    }

    #[test]
    fn a_last_segment_two_globs_bring_in_as_a_module_and_a_value_is_the_value() {
        assert_eq!(
            resolved(
                &two_globs_bring_in_a_module_and_a_value(),
                &at("app", ""),
                "crate::b::x"
            ),
            Some(("app".into(), "f".into(), Some("x".into())))
        );
    }

    #[test]
    fn a_segment_before_the_last_two_globs_bring_in_as_a_module_and_a_value_is_the_module() {
        assert_eq!(
            resolved(
                &two_globs_bring_in_a_module_and_a_value(),
                &at("app", ""),
                "crate::b::x::thing"
            ),
            Some(("app".into(), "m.x".into(), Some("thing".into())))
        );
    }

    #[test]
    fn a_path_through_a_bare_name_two_globs_bring_in_as_a_module_and_a_value_is_the_module() {
        assert_eq!(
            resolved(
                &two_globs_bring_in_a_module_and_a_value(),
                &at("app", "b"),
                "x::thing"
            ),
            Some(("app".into(), "m.x".into(), Some("thing".into())))
        );
    }

    #[test]
    fn a_use_of_a_bare_name_two_globs_bring_in_as_a_module_and_a_value_brings_in_both() {
        assert_eq!(
            resolve_use(
                &two_globs_bring_in_a_module_and_a_value(),
                &at("app", "b"),
                &p("x")
            ),
            Some(Imported::Both {
                module: Resolved {
                    module: at("app", "m.x"),
                    item: None
                },
                item: Resolved {
                    module: at("app", "f"),
                    item: Some("x".into())
                },
            })
        );
    }

    #[test]
    fn a_path_through_an_alias_of_a_name_two_globs_bring_in_as_a_module_and_a_value_is_the_module()
    {
        let mut t = two_globs_bring_in_a_module_and_a_value();
        let b = t.module_mut(&TargetKey::main("app"), &m("b"));
        b.reexport("y", p("x"));
        assert_eq!(
            resolved(&t, &at("app", ""), "crate::b::y::thing"),
            Some(("app".into(), "m.x".into(), Some("thing".into())))
        );
    }

    #[test]
    fn a_path_through_a_name_two_globs_bring_in_is_the_module_whichever_glob_comes_first() {
        let mut t = two_globs_bring_in_a_module_and_a_value();
        t.module_mut(&TargetKey::main("app"), &m("b"))
            .globs
            .reverse();
        assert_eq!(
            resolved(&t, &at("app", "b"), "x::thing"),
            Some(("app".into(), "m.x".into(), Some("thing".into())))
        );
    }

    /// `app` with `b` globbing `crate::pre`, which re-exports `Conf` from
    /// outside the model, and then `crate::m`, which defines `Conf`.
    fn globs_bring_in_a_name_from_outside_and_inside_the_model() -> ResolveTree {
        let mut t = ResolveTree::default();
        let app = TargetKey::main("app");
        t.add_target(app.clone());
        let b = t.module_mut(&app, &m("b"));
        b.globs.push((p("crate::pre"), false));
        b.globs.push((p("crate::m"), false));
        let pre = t.module_mut(&app, &m("pre"));
        pre.reexport("Conf", p("ext_derive::Conf"));
        define_item(&mut t, "m", "Conf");
        t
    }

    #[test]
    fn an_item_one_glob_defines_outranks_one_another_glob_reexports_from_outside_the_model() {
        assert_eq!(
            resolved(
                &globs_bring_in_a_name_from_outside_and_inside_the_model(),
                &at("app", "b"),
                "Conf"
            ),
            Some(("app".into(), "m".into(), Some("Conf".into())))
        );
    }

    #[test]
    fn a_path_through_a_name_globs_bring_in_from_outside_and_inside_the_model_is_the_item_inside() {
        assert_eq!(
            resolved(
                &globs_bring_in_a_name_from_outside_and_inside_the_model(),
                &at("app", "b"),
                "Conf::new"
            ),
            Some(("app".into(), "m".into(), Some("Conf".into())))
        );
    }

    #[test]
    fn a_name_a_glob_brings_in_only_from_outside_the_model_leaves_the_model() {
        let mut t = ResolveTree::default();
        let app = TargetKey::main("app");
        t.add_target(app.clone());
        t.module_mut(&app, &m("a"))
            .globs
            .push((p("crate::pre"), true));
        let pre = t.module_mut(&app, &m("pre"));
        pre.reexport("spawn", p("std::mem::drop"));
        assert_eq!(resolved(&t, &at("app", ""), "crate::a::spawn"), None);
    }

    #[test]
    fn a_private_function_a_glob_cannot_bring_in_does_not_outrank_a_child_module() {
        let mut t = glob_beside_a_child_module();
        define_item(&mut t, "p", "x");
        t.module_mut(&TargetKey::main("app"), &m("p"))
            .restricted_values
            .insert("x".into(), m("p"));
        assert_eq!(
            resolved(&t, &at("app", ""), "crate::a::x"),
            Some(("app".into(), "a.x".into(), None))
        );
    }

    #[test]
    fn a_module_a_glob_reexports_through_a_second_reexport_does_not_outrank_a_child_module() {
        let mut t = glob_beside_a_child_module();
        let app = TargetKey::main("app");
        let provider = t.module_mut(&app, &m("p"));
        provider.reexport("x", p("crate::facade::x"));
        let facade = t.module_mut(&app, &m("facade"));
        facade.reexport("x", p("crate::real::x"));
        t.module_mut(&app, &m("real.x"));
        assert_eq!(
            resolve_use(&t, &at("app", ""), &p("crate::a::x")),
            Some(Imported::One(Resolved {
                module: at("app", "a.x"),
                item: None
            }))
        );
    }

    /// `app` with `a` importing `crate::util::{helper, Thing}` privately,
    /// `a.imp` globbing `super`, and `util` defining both.
    fn glob_of_a_parent_with_private_imports() -> ResolveTree {
        let mut t = ResolveTree::default();
        let app = TargetKey::main("app");
        t.add_target(app.clone());
        let a = t.module_mut(&app, &m("a"));
        a.import("helper", p("crate::util::helper"));
        a.import("Thing", p("crate::util::Thing"));
        t.module_mut(&app, &m("a.imp"))
            .globs
            .push((p("super"), false));
        define_item(&mut t, "util", "helper");
        t.module_mut(&TargetKey::main("app"), &m("util"))
            .define_type("Thing");
        t
    }

    #[test]
    fn a_glob_of_the_parent_brings_in_a_function_it_imports_privately() {
        assert_eq!(
            resolved(
                &glob_of_a_parent_with_private_imports(),
                &at("app", "a.imp"),
                "helper"
            ),
            Some(("app".into(), "util".into(), Some("helper".into())))
        );
    }

    #[test]
    fn a_path_through_a_type_a_glob_of_the_parent_brings_in_from_its_private_imports_is_the_type() {
        assert_eq!(
            resolved(
                &glob_of_a_parent_with_private_imports(),
                &at("app", "a.imp"),
                "Thing::new"
            ),
            Some(("app".into(), "util".into(), Some("Thing".into())))
        );
    }

    #[test]
    fn a_function_a_private_glob_brings_in_beside_a_child_module_is_seen_from_a_descendant() {
        let mut t = private_glob_beside_a_child_module();
        define_item(&mut t, "p", "x");
        t.module_mut(&TargetKey::main("app"), &m("a.c"));
        assert_eq!(
            resolved(&t, &at("app", "a.c"), "super::x"),
            Some(("app".into(), "p".into(), Some("x".into())))
        );
    }

    #[test]
    fn a_call_through_a_glob_of_a_name_its_provider_imports_from_outside_the_model_leaves_the_model()
     {
        let mut t = ResolveTree::default();
        let app = TargetKey::main("app");
        let dep = TargetKey::main("dep");
        t.add_target(app.clone());
        t.add_target(dep.clone());
        t.add_extern(&app, "dep", dep.clone());
        let root = t.module_mut(&dep, &[]);
        root.reexport("spawn", p("std::mem::drop"));
        t.module_mut(&dep, &m("spawn"));
        t.module_mut(&app, &[]).globs.push((p("dep"), false));
        assert_eq!(resolved(&t, &at("app", ""), "spawn"), None);
    }

    #[test]
    fn a_type_a_glob_brings_in_does_not_outrank_a_child_module_of_the_same_name() {
        let mut t = glob_beside_a_child_module();
        t.module_mut(&TargetKey::main("app"), &m("p"))
            .define_type("x");
        assert_eq!(
            resolved(&t, &at("app", ""), "crate::a::x"),
            Some(("app".into(), "a.x".into(), None))
        );
    }

    #[test]
    fn a_path_through_a_type_the_module_defines_is_the_type_beside_a_module_a_glob_brings_in() {
        let mut t = ResolveTree::default();
        let app = TargetKey::main("app");
        t.add_target(app.clone());
        let a = t.module_mut(&app, &m("a"));
        a.define_type("T");
        a.globs.push((p("crate::p"), false));
        t.module_mut(&app, &m("p.T"));
        assert_eq!(
            resolved(&t, &at("app", "a"), "T::new"),
            Some(("app".into(), "a".into(), Some("T".into())))
        );
    }

    #[test]
    fn an_import_whose_path_starts_with_its_own_name_starts_at_the_crate_of_that_name() {
        let mut t = ResolveTree::default();
        let app = TargetKey::main("app");
        let tool = TargetKey::main("tool");
        t.add_target(app.clone());
        t.add_target(tool.clone());
        t.add_extern(&app, "tool", tool.clone());
        t.module_mut(&tool, &[]).define("tool");
        t.module_mut(&app, &[]).import("tool", p("tool::tool"));
        assert_eq!(
            resolved(&t, &at("app", ""), "tool"),
            Some(("tool".into(), "".into(), Some("tool".into())))
        );
    }

    #[test]
    fn a_path_through_an_unrenamed_extern_crate_enters_that_crate() {
        let mut t = ResolveTree::default();
        let app = TargetKey::main("app");
        let dep = TargetKey::main("dep");
        t.add_target(app.clone());
        t.add_target(dep.clone());
        t.add_extern(&app, "dep", dep.clone());
        t.module_mut(&dep, &[]).define("x");
        t.module_mut(&app, &[]).import("dep", p("dep"));
        assert_eq!(
            resolved(&t, &at("app", ""), "dep::x"),
            Some(("dep".into(), "".into(), Some("x".into())))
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
