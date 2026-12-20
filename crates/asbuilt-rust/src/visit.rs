//! What one parsed file references, per module: every `use`, every
//! path in a type, expression or pattern, every `impl Trait for`, and
//! the names the module defines. Pure over a `syn::File`; the tests
//! parse strings. A macro invocation's body is parsed as Rust where it
//! is Rust (comma-separated expressions, statements, or items), so
//! `fuzz_target!`, `assert_eq!` and both forms of `vec!` yield their
//! references; a body in another syntax (Leptos `view!`, `macro_rules!`
//! arms) yields only the macro's own path. Method calls on values are
//! not paths and produce no reference.

use std::collections::{BTreeMap, BTreeSet};

use asbuilt_core::RelationKind;
use syn::punctuated::Punctuated;
use syn::visit::{self, Visit};
use syn::{Expr, Item, ItemMod, Token, UseTree, Visibility};

use crate::walk::{ModulePath, is_cfg_test};

/// How a path starts.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Anchor {
    /// `crate::`
    Crate,
    /// `self::`
    SelfMod,
    /// `super::` this many times
    Super(usize),
    /// `::x::` (an explicit extern crate)
    Extern,
    /// a plain identifier
    Bare,
}

/// A path as written, minus its anchor tokens.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct RawPath {
    pub anchor: Anchor,
    pub segments: Vec<String>,
}

impl RawPath {
    /// From the identifiers of a path. `None` for a `Self::` path (it
    /// names the enclosing impl's type, a local) and for an empty path.
    pub fn from_segments(leading_colon: bool, segments: Vec<String>) -> Option<Self> {
        if leading_colon {
            return (!segments.is_empty()).then_some(RawPath {
                anchor: Anchor::Extern,
                segments,
            });
        }
        let mut segments = segments.into_iter().peekable();
        let first = segments.peek()?.clone();
        let anchor = match first.as_str() {
            "crate" => {
                segments.next();
                Anchor::Crate
            }
            "self" => {
                segments.next();
                Anchor::SelfMod
            }
            "super" => {
                let mut n = 0;
                while segments.peek().is_some_and(|s| s == "super") {
                    segments.next();
                    n += 1;
                }
                Anchor::Super(n)
            }
            "Self" => return None,
            _ => Anchor::Bare,
        };
        Some(RawPath {
            anchor,
            segments: segments.collect(),
        })
    }

    /// From `crate::a::B`-style text; the test-side spelling.
    pub fn parse(text: &str) -> Option<Self> {
        let leading = text.starts_with("::");
        let segments: Vec<String> = text
            .trim_start_matches("::")
            .split("::")
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect();
        Self::from_segments(leading, segments)
    }

    fn from_syn(path: &syn::Path) -> Option<Self> {
        Self::from_segments(
            path.leading_colon.is_some(),
            path.segments.iter().map(|s| s.ident.to_string()).collect(),
        )
    }
}

/// One name a `use` brings into scope (or, for a glob, a module whose
/// names it brings in).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UseEntry {
    pub path: RawPath,
    /// The local name; for a glob, the last segment of the path.
    pub alias: String,
    pub glob: bool,
    /// Any visibility but the default: this module re-exports the name.
    pub reexport: bool,
    /// `x::{self}`: the module `x` alone, not an item of the same name.
    pub module_only: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawRef {
    pub path: RawPath,
    pub kind: RelationKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ModuleFacts {
    /// Items this module defines, by name.
    pub defines: BTreeSet<String>,
    /// The structs, enums, unions, traits, and type aliases among
    /// `defines` outside any function body: the items a path can name in
    /// the namespace modules share.
    pub types: BTreeSet<String>,
    /// The functions, constants, and statics among `defines` outside any
    /// function body: the items a path can name beside a module of the
    /// same name.
    pub values: BTreeSet<String>,
    /// The modules and items in the namespace types share whose
    /// visibility stops at a module, to that module: their own for no
    /// `pub` or `pub(self)`, the crate root for `pub(crate)`, the parent
    /// for `pub(super)`. Under several `#[cfg]`s, the widest counts.
    pub restricted_types: BTreeMap<String, ModulePath>,
    /// The items among `values` whose visibility stops at a module, the
    /// same way.
    pub restricted_values: BTreeMap<String, ModulePath>,
    pub uses: Vec<UseEntry>,
    pub refs: Vec<RawRef>,
}

/// Associated functions treated as construction when called on a type.
pub const CONSTRUCTOR_NAMES: &[&str] = &["builder", "default", "from", "new", "try_new"];
const CONSTRUCTOR_PREFIXES: &[&str] = &["from_", "new_", "with_"];

/// Whether `Type::name()` constructs a `Type`.
pub fn is_constructor_name(name: &str) -> bool {
    CONSTRUCTOR_NAMES.contains(&name) || CONSTRUCTOR_PREFIXES.iter().any(|p| name.starts_with(p))
}

/// The kind for a call of `path(...)`: `Type::new()` constructs,
/// `Type::parse()` and `module::f()` call.
fn call_kind(path: &syn::Path) -> RelationKind {
    let n = path.segments.len();
    if n >= 2 {
        let type_name = path.segments[n - 2].ident.to_string();
        let f = path.segments[n - 1].ident.to_string();
        if type_name.chars().next().is_some_and(char::is_uppercase) && is_constructor_name(&f) {
            return RelationKind::Constructs;
        }
    }
    RelationKind::Calls
}

struct Collector {
    module: ModulePath,
    facts: BTreeMap<ModulePath, ModuleFacts>,
    /// How many blocks (function bodies and the like) enclose the item
    /// being visited.
    block_depth: usize,
    /// The names declared `pub` somewhere, so that a private declaration
    /// of the same name under another `#[cfg]` leaves them public.
    public: BTreeSet<(ModulePath, Namespace, String)>,
}

/// Which of the namespaces a path can name an item in holds it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Namespace {
    Type,
    Value,
}

impl Collector {
    fn here(&mut self) -> &mut ModuleFacts {
        self.facts.entry(self.module.clone()).or_default()
    }

    fn record(&mut self, path: &syn::Path, kind: RelationKind) {
        if let Some(path) = RawPath::from_syn(path) {
            self.here().refs.push(RawRef { path, kind });
        }
    }

    fn define(&mut self, ident: &syn::Ident) {
        self.here().defines.insert(ident.to_string());
    }

    fn define_item(&mut self, ident: &syn::Ident, vis: &Visibility, namespace: Namespace) {
        self.define(ident);
        if self.block_depth == 0 {
            let name = ident.to_string();
            self.declare(&name, vis, namespace);
            let here = self.here();
            match namespace {
                Namespace::Type => here.types.insert(name),
                Namespace::Value => here.values.insert(name),
            };
        }
    }

    /// Record where the visibility of `name`, declared here in
    /// `namespace`, stops.
    fn declare(&mut self, name: &str, vis: &Visibility, namespace: Namespace) {
        let key = (self.module.clone(), namespace, name.to_string());
        let scope = scope(&self.module, vis);
        if scope.is_none() {
            self.public.insert(key.clone());
        }
        let public = self.public.contains(&key);
        let here = self.here();
        let restricted = match namespace {
            Namespace::Type => &mut here.restricted_types,
            Namespace::Value => &mut here.restricted_values,
        };
        match scope {
            Some(scope) if !public => {
                // Every scope is this module or one of its ancestors, so
                // the wider of two is the shorter.
                let len = scope.len();
                restricted.entry(key.2).or_insert(scope).truncate(len);
            }
            _ => {
                restricted.remove(&key.2);
            }
        }
    }
}

/// The module where `vis`, written on an item in `module`, stops its
/// visibility, or `None` for `pub`.
fn scope(module: &ModulePath, vis: &Visibility) -> Option<ModulePath> {
    let path = match vis {
        Visibility::Public(_) => return None,
        Visibility::Inherited => return Some(module.clone()),
        Visibility::Restricted(r) => RawPath::from_syn(&r.path)?,
    };
    let start = match path.anchor {
        Anchor::SelfMod => module.clone(),
        Anchor::Super(n) => module[..module.len().saturating_sub(n)].to_vec(),
        // A 2015 `pub(in a::b)` starts at the crate root.
        Anchor::Crate | Anchor::Bare | Anchor::Extern => vec![],
    };
    Some([start, path.segments].concat())
}

/// One name a use tree brings in.
struct Expanded {
    segments: Vec<String>,
    alias: String,
    glob: bool,
    module_only: bool,
}

fn item_attrs(item: &Item) -> &[syn::Attribute] {
    match item {
        Item::Const(i) => &i.attrs,
        Item::Enum(i) => &i.attrs,
        Item::ExternCrate(i) => &i.attrs,
        Item::Fn(i) => &i.attrs,
        Item::ForeignMod(i) => &i.attrs,
        Item::Impl(i) => &i.attrs,
        Item::Macro(i) => &i.attrs,
        Item::Mod(i) => &i.attrs,
        Item::Static(i) => &i.attrs,
        Item::Struct(i) => &i.attrs,
        Item::Trait(i) => &i.attrs,
        Item::TraitAlias(i) => &i.attrs,
        Item::Type(i) => &i.attrs,
        Item::Union(i) => &i.attrs,
        Item::Use(i) => &i.attrs,
        _ => &[],
    }
}

/// Expand a use tree into the names it brings in.
fn expand_use(tree: &UseTree, prefix: Vec<String>, out: &mut Vec<Expanded>) {
    match tree {
        UseTree::Path(p) => {
            let mut prefix = prefix;
            prefix.push(p.ident.to_string());
            expand_use(&p.tree, prefix, out);
        }
        UseTree::Name(n) => {
            let ident = n.ident.to_string();
            if ident == "self" {
                let alias = prefix.last().cloned().unwrap_or_default();
                out.push(Expanded {
                    segments: prefix,
                    alias,
                    glob: false,
                    module_only: true,
                });
            } else {
                let mut segments = prefix;
                segments.push(ident.clone());
                out.push(Expanded {
                    segments,
                    alias: ident,
                    glob: false,
                    module_only: false,
                });
            }
        }
        UseTree::Rename(r) => {
            let ident = r.ident.to_string();
            let module_only = ident == "self";
            let mut segments = prefix;
            if !module_only {
                segments.push(ident);
            }
            out.push(Expanded {
                segments,
                alias: r.rename.to_string(),
                glob: false,
                module_only,
            });
        }
        UseTree::Glob(_) => {
            let alias = prefix.last().cloned().unwrap_or_default();
            out.push(Expanded {
                segments: prefix,
                alias,
                glob: true,
                module_only: false,
            });
        }
        UseTree::Group(g) => {
            for item in &g.items {
                expand_use(item, prefix.clone(), out);
            }
        }
    }
}

impl<'ast> Visit<'ast> for Collector {
    fn visit_item(&mut self, item: &'ast Item) {
        if is_cfg_test(item_attrs(item)) {
            return;
        }
        match item {
            Item::Struct(i) => self.define_item(&i.ident, &i.vis, Namespace::Type),
            Item::Enum(i) => self.define_item(&i.ident, &i.vis, Namespace::Type),
            Item::Union(i) => self.define_item(&i.ident, &i.vis, Namespace::Type),
            Item::Trait(i) => self.define_item(&i.ident, &i.vis, Namespace::Type),
            Item::TraitAlias(i) => self.define_item(&i.ident, &i.vis, Namespace::Type),
            Item::Type(i) => self.define_item(&i.ident, &i.vis, Namespace::Type),
            Item::Fn(i) => self.define_item(&i.sig.ident, &i.vis, Namespace::Value),
            Item::Const(i) => self.define_item(&i.ident, &i.vis, Namespace::Value),
            Item::Static(i) => self.define_item(&i.ident, &i.vis, Namespace::Value),
            Item::Mod(i) if self.block_depth == 0 => {
                self.declare(&i.ident.to_string(), &i.vis, Namespace::Type)
            }
            Item::Macro(i) => {
                if let Some(ident) = &i.ident {
                    self.define(ident);
                }
            }
            _ => {}
        }
        visit::visit_item(self, item);
    }

    fn visit_item_mod(&mut self, m: &'ast ItemMod) {
        // `visit_item` already dropped `#[cfg(test)]` modules.
        let Some((_, items)) = &m.content else { return };
        self.module.push(m.ident.to_string());
        self.here();
        for item in items {
            self.visit_item(item);
        }
        self.module.pop();
    }

    fn visit_item_use(&mut self, u: &'ast syn::ItemUse) {
        let reexport = !matches!(u.vis, Visibility::Inherited);
        let mut entries = Vec::new();
        expand_use(&u.tree, Vec::new(), &mut entries);
        for e in entries {
            if let Some(path) = RawPath::from_segments(u.leading_colon.is_some(), e.segments) {
                self.here().uses.push(UseEntry {
                    path,
                    alias: e.alias,
                    glob: e.glob,
                    reexport,
                    module_only: e.module_only,
                });
            }
        }
    }

    // Each of the three below records its path once with the strong
    // kind and then walks only the rest of the node, so the same path
    // is not also recorded as a type mention by `visit_path`.

    /// `extern crate x as y;` brings `y` into scope as the crate `x`.
    fn visit_item_extern_crate(&mut self, e: &'ast syn::ItemExternCrate) {
        let alias = e
            .rename
            .as_ref()
            .map(|(_, ident)| ident.to_string())
            .unwrap_or_else(|| e.ident.to_string());
        self.here().uses.push(UseEntry {
            path: RawPath {
                anchor: Anchor::Bare,
                segments: vec![e.ident.to_string()],
            },
            alias,
            glob: false,
            reexport: !matches!(e.vis, Visibility::Inherited),
            module_only: false,
        });
    }

    fn visit_item_impl(&mut self, i: &'ast syn::ItemImpl) {
        if let Some((trait_path, _)) = &i.trait_ {
            self.record(trait_path, RelationKind::Implements);
            self.visit_generics(&i.generics);
            self.visit_type(&i.self_ty);
            for item in &i.items {
                self.visit_impl_item(item);
            }
            return;
        }
        visit::visit_item_impl(self, i);
    }

    fn visit_expr_struct(&mut self, e: &'ast syn::ExprStruct) {
        self.record(&e.path, RelationKind::Constructs);
        if let Some(qself) = &e.qself {
            self.visit_qself(qself);
        }
        for field in &e.fields {
            self.visit_field_value(field);
        }
        if let Some(rest) = &e.rest {
            self.visit_expr(rest);
        }
    }

    fn visit_expr_call(&mut self, e: &'ast syn::ExprCall) {
        if let Expr::Path(p) = &*e.func {
            self.record(&p.path, call_kind(&p.path));
            if let Some(qself) = &p.qself {
                self.visit_qself(qself);
            }
            for arg in &e.args {
                self.visit_expr(arg);
            }
            return;
        }
        visit::visit_expr_call(self, e);
    }

    fn visit_block(&mut self, b: &'ast syn::Block) {
        self.block_depth += 1;
        visit::visit_block(self, b);
        self.block_depth -= 1;
    }

    fn visit_path(&mut self, p: &'ast syn::Path) {
        self.record(p, RelationKind::NamesType);
        visit::visit_path(self, p);
    }

    /// The macro's path is a reference; its body is walked when it
    /// parses as comma-separated expressions (one expression included),
    /// as statements (`vec![x; n]`, a `let` list, items), or as a file
    /// (items under an inner attribute), in that order. `Collector` stores
    /// nothing borrowed, so the parsed body can be walked with its own
    /// shorter lifetime.
    fn visit_macro(&mut self, m: &'ast syn::Macro) {
        self.visit_path(&m.path);
        if m.path.is_ident("macro_rules") {
            return;
        }
        if let Ok(exprs) = m.parse_body_with(Punctuated::<Expr, Token![,]>::parse_terminated) {
            for expr in &exprs {
                Visit::visit_expr(self, expr);
            }
        } else if let Ok(stmts) = m.parse_body_with(syn::Block::parse_within) {
            for stmt in &stmts {
                Visit::visit_stmt(self, stmt);
            }
        } else if let Ok(file) = m.parse_body::<syn::File>() {
            for item in &file.items {
                Visit::visit_item(self, item);
            }
        }
    }

    /// `#[derive(a::B)]` names each listed path; any other attribute
    /// names its own path (an attribute macro from another crate is a
    /// reference; `cfg`, `doc` and friends are single segments the
    /// aggregation drops). Attribute arguments are tokens and are not
    /// walked.
    fn visit_attribute(&mut self, a: &'ast syn::Attribute) {
        if a.path().is_ident("derive") {
            if let Ok(paths) =
                a.parse_args_with(Punctuated::<syn::Path, Token![,]>::parse_terminated)
            {
                for path in &paths {
                    self.record(path, RelationKind::NamesType);
                }
            }
            return;
        }
        self.record(a.path(), RelationKind::NamesType);
    }
}

/// The facts of every module whose items live in `file`, keyed by
/// module path; `module` is the path of the file's top-level items.
pub fn collect(file: &syn::File, module: &ModulePath) -> BTreeMap<ModulePath, ModuleFacts> {
    let mut c = Collector {
        module: module.clone(),
        facts: BTreeMap::new(),
        block_depth: 0,
        public: BTreeSet::new(),
    };
    c.here();
    for item in &file.items {
        c.visit_item(item);
    }
    c.facts
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(src: &str) -> ModuleFacts {
        facts_at(src, &[])
    }

    /// The facts of the module at `module`, whose file's items are `src`.
    fn facts_at(src: &str, module: &[&str]) -> ModuleFacts {
        let file = syn::parse_file(src).unwrap();
        let here: ModulePath = module.iter().map(|s| s.to_string()).collect();
        collect(&file, &here).remove(&here).unwrap()
    }

    fn refs(src: &str) -> Vec<(String, RelationKind)> {
        facts(src)
            .refs
            .into_iter()
            .map(|r| {
                (
                    format!("{:?}:{}", r.path.anchor, r.path.segments.join("::")),
                    r.kind,
                )
            })
            .collect()
    }

    fn uses(src: &str) -> Vec<(String, String, bool, bool)> {
        facts(src)
            .uses
            .into_iter()
            .map(|u| {
                (
                    format!("{:?}:{}", u.path.anchor, u.path.segments.join("::")),
                    u.alias,
                    u.glob,
                    u.reexport,
                )
            })
            .collect()
    }

    #[test]
    fn a_use_tree_expands_to_named_imports_renames_and_globs() {
        assert_eq!(
            uses("use a::{b::{C, D as E}, *};"),
            [
                ("Bare:a::b::C".to_string(), "C".to_string(), false, false),
                ("Bare:a::b::D".to_string(), "E".to_string(), false, false),
                ("Bare:a".to_string(), "a".to_string(), true, false),
            ]
        );
    }

    #[test]
    fn a_self_in_a_use_group_names_the_module_itself() {
        assert_eq!(
            uses("use crate::protocol::{self, Page};"),
            [
                (
                    "Crate:protocol".to_string(),
                    "protocol".to_string(),
                    false,
                    false
                ),
                (
                    "Crate:protocol::Page".to_string(),
                    "Page".to_string(),
                    false,
                    false
                ),
            ]
        );
    }

    #[test]
    fn a_pub_use_is_a_reexport_and_a_plain_use_is_not() {
        assert_eq!(
            uses("pub use a::B; pub(crate) use a::C; use a::D;")
                .iter()
                .map(|u| u.3)
                .collect::<Vec<_>>(),
            [true, true, false]
        );
    }

    #[test]
    fn a_use_inside_a_function_body_is_collected() {
        assert_eq!(
            uses("fn f() { use crate::server::object_factory::create_object; }").len(),
            1
        );
    }

    #[test]
    fn a_whole_crate_reexport_is_a_one_segment_bare_use() {
        assert_eq!(
            uses("pub use playwright_rs_trace as trace;"),
            [(
                "Bare:playwright_rs_trace".to_string(),
                "trace".to_string(),
                false,
                true
            )]
        );
    }

    #[test]
    fn an_impl_of_a_trait_records_implements_for_the_trait_path() {
        let r = refs("impl crate::util::Render for crate::a::Deep {}");
        assert!(
            r.contains(&("Crate:util::Render".to_string(), RelationKind::Implements)),
            "{r:?}"
        );
        assert!(
            r.contains(&("Crate:a::Deep".to_string(), RelationKind::NamesType)),
            "{r:?}"
        );
    }

    #[test]
    fn a_struct_literal_constructs() {
        let r = refs("fn f() { crate::a::Thing { x: 1 }; }");
        assert!(
            r.contains(&("Crate:a::Thing".to_string(), RelationKind::Constructs)),
            "{r:?}"
        );
    }

    #[test]
    fn a_constructor_call_on_a_type_constructs_and_another_associated_call_calls() {
        let r = refs(
            "fn f() { crate::a::Thing::new(); crate::a::Thing::parse(); Thing::with_capacity(1); }",
        );
        assert!(
            r.contains(&("Crate:a::Thing::new".to_string(), RelationKind::Constructs)),
            "{r:?}"
        );
        assert!(
            r.contains(&("Crate:a::Thing::parse".to_string(), RelationKind::Calls)),
            "{r:?}"
        );
        assert!(
            r.contains(&(
                "Bare:Thing::with_capacity".to_string(),
                RelationKind::Constructs
            )),
            "{r:?}"
        );
    }

    #[test]
    fn a_call_of_a_module_function_calls() {
        let r = refs("fn f() { crate::a::make(); }");
        assert!(
            r.contains(&("Crate:a::make".to_string(), RelationKind::Calls)),
            "{r:?}"
        );
    }

    #[test]
    fn a_method_call_on_a_value_records_nothing_for_the_method() {
        let r = refs("fn f(c: crate::a::Conn) { c.send(); }");
        assert!(
            r.contains(&("Crate:a::Conn".to_string(), RelationKind::NamesType)),
            "{r:?}"
        );
        assert!(!r.iter().any(|(p, _)| p.contains("send")), "{r:?}");
    }

    #[test]
    fn a_path_is_recorded_once_with_its_strongest_kind() {
        let r = refs("fn f() { crate::a::b(); crate::a::S { x: 1 }; }\nimpl crate::t::T for S {}");
        assert_eq!(r.iter().filter(|(p, _)| p == "Crate:a::b").count(), 1);
        assert_eq!(r.iter().filter(|(p, _)| p == "Crate:a::S").count(), 1);
        assert_eq!(r.iter().filter(|(p, _)| p == "Crate:t::T").count(), 1);
    }

    #[test]
    fn an_attribute_macro_path_is_a_reference_and_its_arguments_are_not_walked() {
        let r = refs("#[my_macros::locator(crate::a::B)] fn f() {}");
        assert!(
            r.contains(&(
                "Bare:my_macros::locator".to_string(),
                RelationKind::NamesType
            )),
            "{r:?}"
        );
        assert!(!r.iter().any(|(p, _)| p == "Crate:a::B"), "{r:?}");
    }

    #[test]
    fn paths_in_types_patterns_and_generic_arguments_name_types() {
        let r = refs("fn f(v: Vec<crate::a::B>) { match v { crate::a::C::D => {} } }");
        assert!(
            r.contains(&("Crate:a::B".to_string(), RelationKind::NamesType)),
            "{r:?}"
        );
        assert!(
            r.contains(&("Crate:a::C::D".to_string(), RelationKind::NamesType)),
            "{r:?}"
        );
        assert!(
            r.contains(&("Bare:Vec".to_string(), RelationKind::NamesType)),
            "{r:?}"
        );
    }

    #[test]
    fn a_cfg_test_module_and_a_cfg_test_item_are_skipped() {
        let r = refs(
            "#[cfg(test)] mod tests { use crate::a::B; }\n#[cfg(test)] fn t() { crate::a::b(); }\nfn kept() { crate::c::d(); }",
        );
        assert_eq!(r, [("Crate:c::d".to_string(), RelationKind::Calls)]);
        assert!(
            facts("#[cfg(test)] mod tests { use crate::a::B; }")
                .uses
                .is_empty()
        );
    }

    #[test]
    fn an_extern_crate_declaration_is_an_import_of_that_crate_under_its_alias() {
        assert_eq!(
            uses("extern crate other as o; pub extern crate third;"),
            [
                ("Bare:other".to_string(), "o".to_string(), false, false),
                ("Bare:third".to_string(), "third".to_string(), false, true),
            ]
        );
    }

    #[test]
    fn a_cfg_test_item_of_every_kind_leaves_no_trace() {
        let items = [
            "const C: u8 = 0;",
            "enum E {}",
            "extern crate foo;",
            "fn f() { crate::a::b(); }",
            "extern \"C\" { fn g(t: crate::a::T); }",
            "impl crate::t::T for S {}",
            "macro_rules! m { () => {} }",
            "mod tests { use crate::a::B; }",
            "static G: u8 = 0;",
            "struct S;",
            "trait T {}",
            "trait TA = T;",
            "type A = u8;",
            "union U { x: u8 }",
            "use crate::a::B;",
        ];
        for item in items {
            let file = syn::parse_file(&format!("#[cfg(test)] {item}")).unwrap();
            let all = collect(&file, &vec![]);
            assert_eq!(all.len(), 1, "{item}: {all:?}");
            assert_eq!(all[&vec![]], ModuleFacts::default(), "{item}");
        }
    }

    #[test]
    fn references_inside_an_inline_module_belong_to_it() {
        let file = syn::parse_file("mod inner { fn f() { crate::a::b(); } }").unwrap();
        let all = collect(&file, &vec!["outer".to_string()]);
        let inner = &all[&vec!["outer".to_string(), "inner".to_string()]];
        assert_eq!(inner.refs.len(), 1);
        assert!(all[&vec!["outer".to_string()]].refs.is_empty());
    }

    #[test]
    fn every_item_kind_with_a_name_is_a_definition() {
        let f = facts(
            "struct S; enum E {} union U { x: u8 } trait T {} trait TA = T; type A = u8; fn f() {} const C: u8 = 0; static G: u8 = 0; macro_rules! m { () => {} }",
        );
        let names: Vec<&str> = f.defines.iter().map(String::as_str).collect();
        assert_eq!(names, ["A", "C", "E", "G", "S", "T", "TA", "U", "f", "m"]);
    }

    const EVERY_NAMED_ITEM: &str = "struct S; enum E {} union U { x: u8 } trait T {} trait TA = T; type A = u8; fn f() {} const C: u8 = 0; static G: u8 = 0; macro_rules! m { () => {} }";

    #[test]
    fn a_struct_an_enum_a_union_a_trait_and_a_type_alias_are_types() {
        let f = facts(EVERY_NAMED_ITEM);
        let names: Vec<&str> = f.types.iter().map(String::as_str).collect();
        assert_eq!(names, ["A", "E", "S", "T", "TA", "U"]);
    }

    #[test]
    fn a_function_a_constant_and_a_static_are_values() {
        let f = facts(EVERY_NAMED_ITEM);
        let names: Vec<&str> = f.values.iter().map(String::as_str).collect();
        assert_eq!(names, ["C", "G", "f"]);
    }

    #[test]
    fn an_item_inside_a_function_body_is_no_value_a_path_can_name() {
        let f = facts("fn outer() { fn inner() {} const C: u8 = 0; }");
        let names: Vec<&str> = f.values.iter().map(String::as_str).collect();
        assert_eq!(names, ["outer"]);
    }

    #[test]
    fn a_type_inside_a_function_body_is_no_type_a_path_can_name() {
        let f = facts("fn outer() { struct Inner; }");
        assert!(f.types.is_empty(), "types: {:?}", f.types);
    }

    fn facts_in_a_b(src: &str) -> ModuleFacts {
        facts_at(src, &["a", "b"])
    }

    fn scopes(restricted: &BTreeMap<String, ModulePath>) -> Vec<(&str, String)> {
        restricted
            .iter()
            .map(|(name, scope)| (name.as_str(), scope.join("::")))
            .collect()
    }

    #[test]
    fn a_restricted_visibility_stops_at_the_module_it_names() {
        let f = facts_in_a_b(
            "pub fn p() {} fn g() {} pub(self) fn s() {} pub(in self) fn t() {} pub(super) fn h() {} pub(crate) fn c() {} pub(in crate::a) fn i() {} pub(in super::super) fn j() {}",
        );
        assert_eq!(
            scopes(&f.restricted_values),
            [
                ("c", "".to_string()),
                ("g", "a::b".to_string()),
                ("h", "a".to_string()),
                ("i", "a".to_string()),
                ("j", "".to_string()),
                ("s", "a::b".to_string()),
                ("t", "a::b".to_string()),
            ]
        );
    }

    #[test]
    fn a_type_and_a_module_are_restricted_in_the_type_namespace() {
        let f = facts_in_a_b("pub struct S; struct P; mod m; pub mod n; pub(crate) mod o {}");
        assert_eq!(
            scopes(&f.restricted_types),
            [
                ("P", "a::b".to_string()),
                ("m", "a::b".to_string()),
                ("o", "".to_string()),
            ]
        );
    }

    #[test]
    fn a_public_value_leaves_a_private_type_of_the_same_name_private() {
        let f = facts("pub fn x() {} struct x;");
        assert_eq!(scopes(&f.restricted_types), [("x", "".to_string())]);
    }

    #[test]
    fn a_private_type_leaves_a_public_value_of_the_same_name_public() {
        let f = facts("struct x; pub fn x() {}");
        assert!(f.restricted_values.is_empty(), "{:?}", f.restricted_values);
    }

    #[test]
    fn a_name_declared_pub_under_one_cfg_and_private_under_another_is_public() {
        let f = facts(
            "#[cfg(unix)] pub fn open() {} #[cfg(not(unix))] fn open() {} #[cfg(a)] fn close() {} #[cfg(b)] pub fn close() {}",
        );
        assert!(f.restricted_values.is_empty(), "{:?}", f.restricted_values);
    }

    #[test]
    fn a_name_restricted_differently_under_two_cfgs_takes_the_wider_scope() {
        let f = facts_in_a_b(
            "#[cfg(a)] fn x() {} #[cfg(b)] pub(crate) fn x() {} #[cfg(a)] pub(super) fn y() {} #[cfg(b)] fn y() {}",
        );
        assert_eq!(
            scopes(&f.restricted_values),
            [("x", "".to_string()), ("y", "a".to_string())]
        );
    }

    #[test]
    fn a_name_public_in_one_module_is_still_restricted_in_another() {
        let file = syn::parse_file("pub fn f() {} mod m { fn f() {} }").unwrap();
        let facts = collect(&file, &vec![]);
        assert_eq!(
            scopes(&facts[&vec!["m".to_string()]].restricted_values),
            [("f", "m".to_string())]
        );
    }

    #[test]
    fn a_module_inside_a_function_body_is_not_recorded_as_restricted() {
        let f = facts("pub fn f() { mod m {} }");
        assert!(f.restricted_types.is_empty(), "{:?}", f.restricted_types);
    }

    #[test]
    fn a_self_import_names_the_module_alone() {
        let only: Vec<(String, bool)> = facts("use a::x::{self}; use b::y::{self as z}; use c::w;")
            .uses
            .into_iter()
            .map(|u| (u.alias, u.module_only))
            .collect();
        assert_eq!(
            only,
            [
                ("x".to_string(), true),
                ("z".to_string(), true),
                ("w".to_string(), false)
            ]
        );
    }

    #[test]
    fn anchors_are_recognized_and_self_type_paths_are_dropped() {
        let r = refs(
            "fn f() { super::super::x::Y; self::x::Y; ::std::x::Y; Self::new(); crate::a::B; }",
        );
        let anchors: Vec<&str> = r
            .iter()
            .map(|(p, _)| p.split(':').next().unwrap())
            .collect();
        assert_eq!(anchors, ["Super(2)", "SelfMod", "Extern", "Crate"]);
    }

    #[test]
    fn a_derive_path_is_a_reference() {
        let r = refs("#[derive(my_macros::Thing)] struct S;");
        assert!(
            r.contains(&("Bare:my_macros::Thing".to_string(), RelationKind::NamesType)),
            "{r:?}"
        );
    }

    #[test]
    fn a_macro_body_that_is_an_expression_yields_its_references_and_the_macro_path() {
        let r = refs("fn f() { fuzz_target!(|data: &[u8]| { crate::a::B::new(data); }); }");
        assert!(
            r.contains(&("Bare:fuzz_target".to_string(), RelationKind::NamesType)),
            "{r:?}"
        );
        assert!(
            r.contains(&("Crate:a::B::new".to_string(), RelationKind::Constructs)),
            "{r:?}"
        );
    }

    #[test]
    fn a_macro_body_that_is_a_comma_list_yields_each_argument_s_references() {
        let r = refs("fn f() { assert_eq!(crate::a::B::X, other::Y, \"{}\", z); }");
        assert!(r.iter().any(|(p, _)| p == "Crate:a::B::X"), "{r:?}");
        assert!(r.iter().any(|(p, _)| p == "Bare:other::Y"), "{r:?}");
    }

    #[test]
    fn a_macro_body_that_is_items_yields_their_references() {
        let r = refs("m! { impl crate::t::Trait for S {} }");
        assert!(
            r.contains(&("Crate:t::Trait".to_string(), RelationKind::Implements)),
            "{r:?}"
        );
    }

    #[test]
    fn a_macro_body_that_is_a_repeat_expression_yields_its_references() {
        let r = refs("fn f() { let v = vec![crate::a::B::default(); 3]; }");
        assert!(r.iter().any(|(p, _)| p == "Crate:a::B::default"), "{r:?}");
    }

    #[test]
    fn a_macro_body_that_is_statements_yields_their_references() {
        let r = refs("fn f() { m! { let x = crate::a::B::new(); x.run(); } }");
        assert!(r.iter().any(|(p, _)| p == "Crate:a::B::new"), "{r:?}");
    }

    #[test]
    fn a_macro_body_of_items_under_an_inner_attribute_yields_their_references() {
        let r = refs("m! { #![allow(dead_code)] struct S(crate::a::B); }");
        assert!(r.iter().any(|(p, _)| p == "Crate:a::B"), "{r:?}");
    }

    #[test]
    fn a_macro_body_in_another_syntax_yields_only_the_macro_path() {
        let r = refs("fn f() { view! { <div class=\"x\">{crate::a::B}</div> }; }");
        assert_eq!(r, [("Bare:view".to_string(), RelationKind::NamesType)]);
        let r = refs("macro_rules! m { ($x:expr) => { crate::a::B::new($x) }; }");
        assert!(!r.iter().any(|(p, _)| p == "Crate:a::B::new"), "{r:?}");
    }

    #[test]
    fn raw_path_parse_matches_from_segments() {
        assert_eq!(
            RawPath::parse("super::super::x").unwrap().anchor,
            Anchor::Super(2)
        );
        assert_eq!(
            RawPath::parse("::pw::Page").unwrap(),
            RawPath {
                anchor: Anchor::Extern,
                segments: vec!["pw".into(), "Page".into()]
            }
        );
        assert_eq!(RawPath::parse("Self::x"), None);
        assert_eq!(RawPath::parse(""), None);
        assert_eq!(
            RawPath::parse("crate").unwrap(),
            RawPath {
                anchor: Anchor::Crate,
                segments: vec![]
            }
        );
    }

    #[test]
    fn constructor_names_are_the_listed_ones_and_the_listed_prefixes() {
        for name in [
            "new",
            "default",
            "builder",
            "from",
            "try_new",
            "new_pair",
            "from_str",
            "with_capacity",
        ] {
            assert!(is_constructor_name(name), "{name}");
        }
        for name in ["parse", "newest", "fromage", "build"] {
            assert!(!is_constructor_name(name), "{name}");
        }
    }
}
