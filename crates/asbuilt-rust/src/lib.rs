//! Rust front-end for asbuilt.
//!
//! Reads a Cargo workspace and produces the language-agnostic model
//! `asbuilt-core` emits: each crate a container, each module a
//! component, each module-to-module reference a relation labeled with
//! the item names it references. The stages, one module each:
//! [`discover`] finds crates and targets with `cargo metadata`,
//! [`walk`] follows `mod` declarations from each target root into a
//! module tree, [`visit`] collects what each file references,
//! [`resolve`] turns those paths into modules and items, and
//! [`aggregate`] makes relations of them; the dependencies each manifest
//! declares come from [`discover`] as well. Only the first two touch the
//! filesystem, through [`source::FileSource`]. [`analyze`] runs them
//! in order; [`RustFrontend`] is the same behind the core's trait.

#![doc(
    html_logo_url = "https://padamson.github.io/asbuilt/mark.svg",
    html_favicon_url = "https://padamson.github.io/asbuilt/mark.svg"
)]

pub mod aggregate;
pub mod config;
pub mod discover;
pub mod error;
pub mod resolve;
pub mod source;
pub mod visit;
pub mod walk;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};

use asbuilt_core::model::{Dependency, DependencyTable, Element, ElementKind, Id, Model};
use asbuilt_core::{Config, Frontend};

pub use config::RustConfig;
pub use error::RustFrontendError;

use aggregate::{EXAMPLES_COMPONENT, TESTS_COMPONENT, element_id};
use discover::{CrateSpec, Table, TargetKind, discover};
use resolve::{Import, Location, ResolveTree, TargetKey, TargetRole};
use source::FsSource;
use visit::ModuleFacts;

/// The tag on a bin target's component when the crate also has a lib.
pub const BIN_TAG: &str = "bin";

/// Whether `root` is a code base this front-end can survey: it has a
/// `Cargo.toml` file at its top level.
///
/// ```
/// use std::path::Path;
///
/// assert!(!asbuilt_rust::detect(Path::new("/no/such/directory")));
/// ```
pub fn detect(root: &Path) -> bool {
    root.join("Cargo.toml").is_file()
}

/// The core's view of this front-end.
pub struct RustFrontend;

impl Frontend for RustFrontend {
    fn name(&self) -> &str {
        "rust"
    }

    fn detect(&self, root: &Path) -> bool {
        detect(root)
    }

    fn analyze(&self, root: &Path, config: &Config) -> asbuilt_core::Result<Model> {
        let rust = RustConfig::from_config(config)?;
        analyze(root, &rust).map_err(|source| asbuilt_core::Error::Frontend {
            frontend: "rust".into(),
            source: Box::new(source),
        })
    }

    fn noun(&self, kind: &str) -> Option<&'static str> {
        match kind {
            "container" => Some("crate"),
            "component" => Some("module"),
            _ => None,
        }
    }
}

/// `path` canonicalized, with the Windows verbatim prefix dropped so
/// `strip_prefix` against the root works.
fn canonical(path: &Path) -> Result<PathBuf, RustFrontendError> {
    let canonical = path
        .canonicalize()
        .map_err(|source| RustFrontendError::Io {
            path: path.to_path_buf(),
            source,
        })?;
    let text = canonical
        .to_str()
        .ok_or_else(|| RustFrontendError::NonUtf8Path {
            path: canonical.clone(),
        })?;
    Ok(PathBuf::from(text.strip_prefix(r"\\?\").unwrap_or(text)))
}

/// `path` relative to `root`, `/`-separated on every platform, `.` for
/// the root itself. `path` must exist; a path that is not under the
/// root is an error.
fn relative(root: &Path, path: &Path) -> Result<String, RustFrontendError> {
    let path = canonical(path)?;
    let rel = path
        .strip_prefix(root)
        .map_err(|_| RustFrontendError::PathOutsideRoot {
            path: path.clone(),
            root: root.to_path_buf(),
        })?;
    let mut parts = Vec::new();
    for component in rel.components() {
        match component {
            Component::Normal(part) => parts.push(
                part.to_str()
                    .ok_or_else(|| RustFrontendError::NonUtf8Path { path: path.clone() })?
                    .to_string(),
            ),
            _ => {
                return Err(RustFrontendError::PathOutsideRoot {
                    path: path.clone(),
                    root: root.to_path_buf(),
                });
            }
        }
    }
    if parts.is_empty() {
        return Ok(".".to_string());
    }
    Ok(parts.join("/"))
}

/// The deepest directory that holds every one of `files`; `None` for no
/// files, or files with no ancestor in common.
fn common_dir(files: &[PathBuf]) -> Option<PathBuf> {
    let (first, rest) = files.split_first()?;
    let mut dir = first.parent()?.to_path_buf();
    for file in rest {
        while !file.starts_with(&dir) {
            dir = dir.parent()?.to_path_buf();
        }
    }
    Some(dir)
}

/// A target's role: the lib (or a bin-only package's default bin) is
/// the crate's main namespace; a bin beside a lib, or a bin that is not
/// the package's default, is its own element (kind `bin`, modules under
/// it); tests, benches and examples collapse per crate.
fn role_of(
    krate: &CrateSpec,
    target: &discover::TargetSpec,
    config: &RustConfig,
) -> Option<TargetRole> {
    match target.kind {
        TargetKind::Lib | TargetKind::ProcMacro => Some(TargetRole::Main),
        TargetKind::Bin => {
            if krate.lib.is_none() && target.name.replace('-', "_") == krate.crate_name {
                Some(TargetRole::Main)
            } else {
                Some(TargetRole::Bin(target.name.clone()))
            }
        }
        TargetKind::Test | TargetKind::Bench => config
            .include_tests
            .then(|| TargetRole::Tests(target.name.clone())),
        TargetKind::Example => config
            .include_examples
            .then(|| TargetRole::Examples(target.name.clone())),
    }
}

fn element(id: Id, kind: ElementKind, title: String) -> Element {
    Element {
        id,
        kind,
        title,
        description: None,
        technology: None,
        path: None,
        tags: vec![],
    }
}

/// Each surveyed crate's directory, as [`same_dir`] spells it, to its
/// crate name.
fn surveyed(crates: &[CrateSpec]) -> BTreeMap<PathBuf, &str> {
    crates
        .iter()
        .map(|krate| (same_dir(&krate.manifest_dir), krate.crate_name.as_str()))
        .collect()
}

/// `dir` canonicalized, so two `cargo metadata` runs that reach one
/// crate by different paths agree on it; as given when it does not exist.
fn same_dir(dir: &Path) -> PathBuf {
    dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf())
}

/// What each surveyed crate declares in `[dependencies]` and
/// `[build-dependencies]`, with a `path` dependency on a surveyed crate's
/// directory resolved to that crate's element.
fn dependencies(crates: &[CrateSpec]) -> Vec<Dependency> {
    let surveyed = surveyed(crates);
    crates
        .iter()
        .flat_map(|krate| {
            krate.dependencies.iter().filter_map(|declared| {
                let table = match declared.table {
                    Table::Normal => DependencyTable::Normal,
                    Table::Build => DependencyTable::Build,
                    Table::Dev => return None,
                };
                Some(Dependency {
                    from: vec![krate.crate_name.clone()],
                    package: declared.package.clone(),
                    element: declared
                        .path
                        .as_deref()
                        .and_then(|dir| surveyed.get(&same_dir(dir)))
                        .map(|crate_name| vec![crate_name.to_string()]),
                    table,
                    platform: declared.platform.clone(),
                })
            })
        })
        .collect()
}

/// The crate names code in `krate`'s target of `role` may start a path
/// with, each to the surveyed crate it means: the crate's own lib, when
/// it has one (the lib itself names it after `extern crate self as`);
/// each `path` dependency on a surveyed crate,
/// under the name the code uses for it; and, for tests and examples, each
/// `path` dev-dependency too. A build dependency is the build script's
/// alone, and the survey reads no build script.
fn names_in_scope(
    krate: &CrateSpec,
    role: &TargetRole,
    surveyed: &BTreeMap<PathBuf, &str>,
) -> BTreeMap<String, String> {
    let tests_or_examples = matches!(role, TargetRole::Tests(_) | TargetRole::Examples(_));
    let mut names = BTreeMap::new();
    if krate.lib.is_some() {
        names.insert(krate.crate_name.clone(), krate.crate_name.clone());
    }
    for declared in &krate.dependencies {
        let visible = match declared.table {
            Table::Normal => true,
            Table::Dev => tests_or_examples,
            Table::Build => false,
        };
        let Some(crate_name) = declared
            .path
            .as_deref()
            .and_then(|dir| surveyed.get(&same_dir(dir)))
        else {
            continue;
        };
        if visible {
            let name = declared
                .rename
                .as_ref()
                .map_or_else(|| crate_name.to_string(), |r| r.replace('-', "_"));
            names.insert(name, crate_name.to_string());
        }
    }
    names
}

/// Survey the workspace at `root` into a model.
pub fn analyze(root: &Path, config: &RustConfig) -> Result<Model, RustFrontendError> {
    let root_canonical = canonical(root)?;
    let crates = discover(root, config)?;
    let surveyed = surveyed(&crates);

    let mut tree = ResolveTree::default();
    let mut facts: BTreeMap<Location, ModuleFacts> = BTreeMap::new();
    let mut elements: Vec<Element> = Vec::new();
    let mut ids: BTreeSet<Id> = BTreeSet::new();

    /// Push an element unless its id is already taken: a bin named like
    /// a module, or a module named `tests` or `examples`.
    fn add(
        elements: &mut Vec<Element>,
        ids: &mut BTreeSet<Id>,
        element: Element,
        package: &str,
    ) -> Result<(), RustFrontendError> {
        if !ids.insert(element.id.clone()) {
            return Err(RustFrontendError::TargetNameCollision {
                package: package.to_string(),
                name: element.id.last().cloned().unwrap_or_default(),
            });
        }
        elements.push(element);
        Ok(())
    }

    for krate in &crates {
        let crate_id = vec![krate.crate_name.clone()];
        let mut container = element(
            crate_id.clone(),
            ElementKind::Container,
            krate.package.clone(),
        );
        container.technology = Some(krate.technology.to_string());
        let crate_dir = canonical(&krate.manifest_dir)?;
        container.path = Some(relative(&root_canonical, &crate_dir)?);
        let container_index = elements.len();
        add(&mut elements, &mut ids, container, &krate.package)?;
        let mut synthetic: BTreeSet<Id> = BTreeSet::new();

        for target in &krate.targets {
            let Some(role) = role_of(krate, target, config) else {
                continue;
            };
            let key = TargetKey {
                crate_name: krate.crate_name.clone(),
                role: role.clone(),
            };
            let module_tree = walk::load_tree(&target.root, &FsSource)?;
            tree.add_target(key.clone());
            for (name, crate_name) in names_in_scope(krate, &role, &surveyed) {
                tree.add_extern(&key, &name, TargetKey::main(&crate_name));
            }

            for (path, node) in &module_tree.modules {
                tree.module_mut(&key, path)
                    .children
                    .extend(node.children.iter().cloned());
            }
            for file in &module_tree.files {
                for (module, collected) in visit::collect(&file.ast, &file.module) {
                    let node = tree.module_mut(&key, &module);
                    node.defines.extend(collected.defines.iter().cloned());
                    node.types.extend(collected.types);
                    node.values.extend(collected.values);
                    node.restricted_types.extend(collected.restricted_types);
                    node.restricted_values.extend(collected.restricted_values);
                    for u in &collected.uses {
                        if u.glob {
                            node.globs.push((u.path.clone(), u.reexport));
                        } else if u.alias != "_" {
                            let imports = if u.module_only {
                                node.module_imports_later.insert(u.alias.clone());
                                &mut node.module_imports
                            } else {
                                node.module_imports_later.remove(&u.alias);
                                &mut node.imports
                            };
                            imports.insert(
                                u.alias.clone(),
                                Import {
                                    path: u.path.clone(),
                                    reexport: u.reexport,
                                },
                            );
                        }
                    }
                    let entry = facts
                        .entry(Location {
                            target: key.clone(),
                            module: module.clone(),
                        })
                        .or_default();
                    entry.defines.extend(collected.defines);
                    entry.uses.extend(collected.uses);
                    entry.refs.extend(collected.refs);
                }
            }

            match &role {
                TargetRole::Main | TargetRole::Bin(_) => {
                    for (path, node) in &module_tree.modules {
                        let loc = Location {
                            target: key.clone(),
                            module: path.clone(),
                        };
                        let id = element_id(&loc);
                        if id == crate_id {
                            elements[container_index].description = node.doc.clone();
                            continue;
                        }
                        let title = id.last().cloned().unwrap_or_default();
                        let mut component = element(id, ElementKind::Component, title);
                        component.description = node.doc.clone();
                        component.path = Some(relative(&root_canonical, &node.file)?);
                        // A bin's root is its own kind and tagged too; its
                        // submodules are components like the lib's.
                        if path.is_empty() {
                            component.kind = ElementKind::Bin;
                            component.tags.push(BIN_TAG.to_string());
                        }
                        add(&mut elements, &mut ids, component, &krate.package)?;
                    }
                }
                TargetRole::Tests(_) | TargetRole::Examples(_) => {
                    let loc = Location {
                        target: key.clone(),
                        module: vec![],
                    };
                    let id = element_id(&loc);
                    if !synthetic.insert(id.clone()) {
                        continue;
                    }
                    let (name, kind) = if matches!(role, TargetRole::Tests(_)) {
                        (TESTS_COMPONENT, ElementKind::Tests)
                    } else {
                        (EXAMPLES_COMPONENT, ElementKind::Examples)
                    };
                    let mut component = element(id, kind, name.to_string());
                    component.tags.push(name.to_string());
                    let kinds: &[TargetKind] = if matches!(role, TargetRole::Tests(_)) {
                        &[TargetKind::Test, TargetKind::Bench]
                    } else {
                        &[TargetKind::Example]
                    };
                    let folded = krate
                        .targets
                        .iter()
                        .filter(|t| kinds.contains(&t.kind))
                        .map(|t| canonical(&t.root))
                        .collect::<Result<Vec<_>, _>>()?;
                    // The deepest directory holding every target folded in,
                    // compared canonical because cargo reports a custom path
                    // as written (`member/../shared/it.rs`): `tests` for the
                    // usual layout, `benches` for benches alone, the crate
                    // itself when tests and benches are siblings. Nothing
                    // above the surveyed root can be named, so a target out
                    // there leaves the crate directory.
                    let dir = common_dir(&folded)
                        .filter(|dir| dir.starts_with(&root_canonical))
                        .unwrap_or_else(|| crate_dir.clone());
                    component.path = Some(relative(&root_canonical, &dir)?);
                    add(&mut elements, &mut ids, component, &krate.package)?;
                }
            }
        }
    }

    let relations = aggregate::relations(&tree, &facts);
    let mut model = Model {
        elements,
        relations,
        dependencies: dependencies(&crates),
        ..Default::default()
    };
    model.normalize();
    Ok(model)
}

#[cfg(test)]
mod tests {
    use super::*;
    use discover::{DeclaredDependency, Table};
    use std::fs;

    fn crate_at(package: &str, dir: &str, dependencies: Vec<DeclaredDependency>) -> CrateSpec {
        CrateSpec {
            package: package.into(),
            crate_name: package.into(),
            lib: Some(TargetKind::Lib),
            technology: "library crate",
            manifest_path: Path::new(dir).join("Cargo.toml"),
            manifest_dir: dir.into(),
            targets: Vec::new(),
            dependencies,
        }
    }

    fn on_path(package: &str, dir: &str, table: Table) -> DeclaredDependency {
        DeclaredDependency {
            package: package.into(),
            rename: None,
            path: Some(dir.into()),
            table,
            platform: None,
        }
    }

    /// The names in scope for `app`'s target of `role`, beside its own,
    /// with `app` at `/w/app` declaring `dependency` on `core-lib` at
    /// `/w/core-lib`, whose lib target is `core_lib`.
    fn declared_in_scope(
        role: TargetRole,
        dependency: DeclaredDependency,
    ) -> BTreeMap<String, String> {
        let mut core = crate_at("core-lib", "/w/core-lib", vec![]);
        core.crate_name = "core_lib".into();
        let app = crate_at("app", "/w/app", vec![dependency]);
        let crates = [core, app];
        let mut names = names_in_scope(&crates[1], &role, &surveyed(&crates));
        names.remove("app");
        names
    }

    fn core_lib(table: Table) -> DeclaredDependency {
        on_path("core-lib", "/w/core-lib", table)
    }

    fn named(names: &[(&str, &str)]) -> BTreeMap<String, String> {
        names
            .iter()
            .map(|(name, krate)| (name.to_string(), krate.to_string()))
            .collect()
    }

    fn tests_role() -> TargetRole {
        TargetRole::Tests("smoke".into())
    }

    #[test]
    fn a_path_dependency_is_in_scope_under_its_crates_lib_name() {
        assert_eq!(
            declared_in_scope(TargetRole::Main, core_lib(Table::Normal)),
            named(&[("core_lib", "core_lib")])
        );
    }

    #[test]
    fn a_renamed_path_dependency_is_in_scope_under_its_rename() {
        let mut renamed = core_lib(Table::Normal);
        renamed.rename = Some("my-base".into());
        assert_eq!(
            declared_in_scope(TargetRole::Main, renamed),
            named(&[("my_base", "core_lib")])
        );
    }

    #[test]
    fn a_registry_dependency_is_not_in_scope() {
        let mut registry = core_lib(Table::Normal);
        registry.path = None;
        assert_eq!(declared_in_scope(TargetRole::Main, registry), named(&[]));
    }

    #[test]
    fn a_build_dependency_is_not_in_scope_for_the_lib() {
        assert_eq!(
            declared_in_scope(TargetRole::Main, core_lib(Table::Build)),
            named(&[])
        );
    }

    #[test]
    fn a_dev_dependency_is_not_in_scope_for_the_lib() {
        assert_eq!(
            declared_in_scope(TargetRole::Main, core_lib(Table::Dev)),
            named(&[])
        );
    }

    #[test]
    fn a_dev_dependency_is_not_in_scope_for_a_bin() {
        assert_eq!(
            declared_in_scope(TargetRole::Bin("cli".into()), core_lib(Table::Dev)),
            named(&[])
        );
    }

    #[test]
    fn a_dev_dependency_is_in_scope_for_tests() {
        assert_eq!(
            declared_in_scope(tests_role(), core_lib(Table::Dev)),
            named(&[("core_lib", "core_lib")])
        );
    }

    #[test]
    fn a_dev_dependency_is_in_scope_for_examples() {
        assert_eq!(
            declared_in_scope(TargetRole::Examples("demo".into()), core_lib(Table::Dev)),
            named(&[("core_lib", "core_lib")])
        );
    }

    // The lib itself among them: code in a lib names its own crate only
    // after `extern crate self as app;`, which the visitor does not follow.
    #[test]
    fn every_target_of_a_crate_with_a_lib_names_that_lib() {
        let crates = [crate_at("app", "/w/app", vec![])];
        for role in [
            TargetRole::Main,
            TargetRole::Bin("cli".into()),
            tests_role(),
            TargetRole::Examples("demo".into()),
        ] {
            assert_eq!(
                names_in_scope(&crates[0], &role, &surveyed(&crates)),
                named(&[("app", "app")]),
                "{role:?}"
            );
        }
    }

    #[test]
    fn a_target_of_a_crate_without_a_lib_has_no_own_lib_to_name() {
        let crates = [{
            let mut app = crate_at("app", "/w/app", vec![]);
            app.lib = None;
            app
        }];
        assert_eq!(
            names_in_scope(&crates[0], &tests_role(), &surveyed(&crates)),
            named(&[])
        );
    }

    #[test]
    fn a_path_dependency_elsewhere_named_like_a_surveyed_crate_names_no_element() {
        let crates = [
            crate_at("utils", "/w/utils", vec![]),
            crate_at(
                "app",
                "/w/app",
                vec![on_path("utils", "/w/vendor/utils", Table::Normal)],
            ),
        ];
        let elements: Vec<_> = dependencies(&crates)
            .into_iter()
            .map(|d| d.element)
            .collect();
        assert_eq!(elements, [None]);
    }

    /// Writes each `(path, text)` under a new temporary directory.
    fn workspace(files: &[(&str, &str)]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for (path, text) in files {
            let path = dir.path().join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        dir
    }

    fn relation_ends(model: &Model) -> Vec<(String, String)> {
        model
            .relations
            .iter()
            .map(|r| (r.source.join("."), r.target.join(".")))
            .collect()
    }

    const CORE_LIB: [(&str, &str); 2] = [
        (
            "core-lib/Cargo.toml",
            "[package]\nname = \"core-lib\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        ),
        ("core-lib/src/lib.rs", "pub fn work() {}\n"),
    ];

    // Cargo refuses a symlinked path to a member of its own workspace, so
    // the spellings can differ only between two `cargo metadata` runs: the
    // root's, and an extra manifest's.
    #[cfg(unix)]
    #[test]
    fn a_path_dependency_through_a_symlink_from_an_extra_manifest_resolves_to_the_crate() {
        let dir = workspace(&[
            ("Cargo.toml", "[workspace]\nmembers = [\"core-lib\"]\n"),
            CORE_LIB[0],
            CORE_LIB[1],
            (
                "site/Cargo.toml",
                "[package]\nname = \"site\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n\
                 [dependencies]\ncore-lib = { path = \"../core-link\" }\n\n[workspace]\n",
            ),
            (
                "site/src/lib.rs",
                "pub fn run() {\n    core_lib::work();\n}\n",
            ),
        ]);
        std::os::unix::fs::symlink("core-lib", dir.path().join("core-link")).unwrap();
        let config = RustConfig {
            extra_manifests: vec!["site/Cargo.toml".into()],
            ..RustConfig::default()
        };

        let model = analyze(dir.path(), &config).unwrap();

        assert_eq!(
            relation_ends(&model),
            [("site".to_string(), "core_lib".to_string())]
        );
    }

    #[test]
    fn a_lib_reaches_its_own_module_through_extern_crate_self() {
        let dir = workspace(&[
            (
                "Cargo.toml",
                "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
            ),
            (
                "src/lib.rs",
                "extern crate self as app;\n\npub mod util {\n    pub fn g() {}\n}\n\n\
                 pub mod b {\n    pub fn f() {\n        app::util::g();\n    }\n}\n",
            ),
        ]);

        let model = analyze(dir.path(), &RustConfig::default()).unwrap();

        assert_eq!(
            relation_ends(&model),
            [("app.b".to_string(), "app.util".to_string())]
        );
    }

    #[test]
    fn a_directory_with_a_cargo_manifest_is_detected() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("Cargo.toml"), "[package]\n").unwrap();
        assert!(detect(dir.path()));
        assert!(RustFrontend.detect(dir.path()));
        assert_eq!(RustFrontend.name(), "rust");
    }

    #[test]
    fn rust_calls_a_container_a_crate() {
        assert_eq!(RustFrontend.noun("container"), Some("crate"));
    }

    #[test]
    fn rust_calls_a_component_a_module() {
        assert_eq!(RustFrontend.noun("component"), Some("module"));
    }

    #[test]
    fn rust_keeps_the_name_of_any_other_kind() {
        assert_eq!(RustFrontend.noun("bin"), None);
    }

    #[test]
    fn a_directory_without_a_cargo_manifest_is_not_detected() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!detect(dir.path()));
        assert!(!RustFrontend.detect(dir.path()));
    }

    #[test]
    fn a_manifest_that_is_a_directory_does_not_count() {
        // `is_file`, not `exists`: a directory named Cargo.toml is not a
        // manifest cargo could read.
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("Cargo.toml")).unwrap();
        assert!(!detect(dir.path()));
    }

    #[test]
    fn a_manifest_in_a_subdirectory_does_not_count_for_the_parent() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("member")).unwrap();
        fs::write(dir.path().join("member/Cargo.toml"), "[package]\n").unwrap();
        assert!(!detect(dir.path()));
    }

    #[test]
    fn a_relative_path_is_slash_separated_and_the_root_itself_is_empty() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("a/b")).unwrap();
        fs::write(dir.path().join("a/b/c.rs"), "").unwrap();
        let root = canonical(dir.path()).unwrap();
        assert_eq!(
            relative(&root, &dir.path().join("a/b/c.rs")).unwrap(),
            "a/b/c.rs"
        );
        assert_eq!(relative(&root, dir.path()).unwrap(), ".");
    }

    #[test]
    fn a_path_outside_the_root_is_an_error_naming_both() {
        let root = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        fs::write(other.path().join("x.rs"), "").unwrap();
        let root_c = canonical(root.path()).unwrap();
        match relative(&root_c, &other.path().join("x.rs")) {
            Err(RustFrontendError::PathOutsideRoot { path, root: r }) => {
                assert!(path.ends_with("x.rs"));
                assert_eq!(r, root_c);
            }
            other => panic!("expected PathOutsideRoot, got {other:?}"),
        }
    }

    fn package_with(files: &[(&str, &str)]) -> tempfile::TempDir {
        package_with_targets(files, "")
    }

    /// A package `server` with `files`, and `targets` (`[[test]]`,
    /// `[[example]]` tables) appended to its manifest.
    fn package_with_targets(files: &[(&str, &str)], targets: &str) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join("Cargo.toml"),
            format!(
                "[package]\nname = \"server\"\nversion = \"0.1.0\"\nedition = \"2021\"\n{targets}"
            ),
        )
        .unwrap();
        for (name, text) in files {
            let path = dir.path().join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        dir
    }

    #[test]
    fn a_bin_named_like_a_lib_module_is_a_collision_naming_both() {
        let dir = package_with(&[
            ("src/lib.rs", "pub mod cli;"),
            ("src/cli.rs", ""),
            ("src/bin/cli.rs", "fn main() {}"),
        ]);
        match analyze(dir.path(), &RustConfig::default()) {
            Err(RustFrontendError::TargetNameCollision { package, name }) => {
                assert_eq!((package.as_str(), name.as_str()), ("server", "cli"));
            }
            other => panic!("expected TargetNameCollision, got {other:?}"),
        }
    }

    #[test]
    fn a_lib_module_named_tests_collides_with_the_tests_component() {
        let dir = package_with(&[
            ("src/lib.rs", "pub mod tests;"),
            ("src/tests.rs", ""),
            ("tests/it.rs", ""),
        ]);
        match analyze(dir.path(), &RustConfig::default()) {
            Err(RustFrontendError::TargetNameCollision { name, .. }) => assert_eq!(name, "tests"),
            other => panic!("expected TargetNameCollision, got {other:?}"),
        }
    }

    fn component_path(dir: &tempfile::TempDir, id: &str) -> Option<String> {
        let model = analyze(dir.path(), &RustConfig::default()).unwrap();
        model
            .elements
            .into_iter()
            .find(|e| e.id.join(".") == id)
            .and_then(|e| e.path)
    }

    // The tests and examples components point at the deepest directory
    // holding every target folded into them.

    #[test]
    fn benches_alone_put_the_tests_component_at_benches() {
        let dir = package_with(&[("src/lib.rs", ""), ("benches/b.rs", "fn main() {}")]);
        assert_eq!(
            component_path(&dir, "server.tests").as_deref(),
            Some("benches")
        );
    }

    #[test]
    fn tests_beside_benches_put_the_tests_component_at_the_crate() {
        let dir = package_with(&[
            ("src/lib.rs", ""),
            ("tests/it.rs", ""),
            ("benches/b.rs", "fn main() {}"),
        ]);
        assert_eq!(component_path(&dir, "server.tests").as_deref(), Some("."));
    }

    #[test]
    fn a_custom_test_path_beside_the_tests_directory_puts_the_component_at_the_crate() {
        // `aa` sorts before `zz`: the path must not depend on which target
        // comes first.
        let dir = package_with_targets(
            &[("src/lib.rs", ""), ("tests/zz.rs", ""), ("it/main.rs", "")],
            "[[test]]\nname = \"aa\"\npath = \"it/main.rs\"\n",
        );
        assert_eq!(component_path(&dir, "server.tests").as_deref(), Some("."));
    }

    #[test]
    fn a_custom_test_path_alone_names_its_directory() {
        let dir = package_with_targets(
            &[("src/lib.rs", ""), ("it/main.rs", "")],
            "[[test]]\nname = \"it\"\npath = \"it/main.rs\"\n",
        );
        assert_eq!(component_path(&dir, "server.tests").as_deref(), Some("it"));
    }

    #[test]
    fn a_test_file_at_the_crate_root_puts_the_component_at_the_crate_not_the_file() {
        let dir = package_with_targets(
            &[("src/lib.rs", ""), ("it.rs", "")],
            "[[test]]\nname = \"it\"\npath = \"it.rs\"\n",
        );
        assert_eq!(component_path(&dir, "server.tests").as_deref(), Some("."));
    }

    #[test]
    fn an_example_under_src_names_src() {
        let dir = package_with_targets(
            &[("src/lib.rs", ""), ("src/demo.rs", "fn main() {}")],
            "[[example]]\nname = \"demo\"\npath = \"src/demo.rs\"\n",
        );
        assert_eq!(
            component_path(&dir, "server.examples").as_deref(),
            Some("src")
        );
    }

    #[test]
    fn a_custom_example_directory_is_named() {
        let dir = package_with_targets(
            &[("src/lib.rs", ""), ("demos/show.rs", "fn main() {}")],
            "[[example]]\nname = \"show\"\npath = \"demos/show.rs\"\n",
        );
        assert_eq!(
            component_path(&dir, "server.examples").as_deref(),
            Some("demos")
        );
    }

    /// A workspace at the root with one member whose test lives at
    /// `test_path`, relative to the member.
    fn member_with_test_at(test_path: &str) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for (name, text) in [
            (
                "Cargo.toml",
                "[workspace]\nmembers = [\"member\"]\nresolver = \"2\"\n".to_string(),
            ),
            (
                "member/Cargo.toml",
                format!(
                    "[package]\nname = \"member\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[[test]]\nname = \"it\"\npath = \"{test_path}\"\n"
                ),
            ),
            ("member/src/lib.rs", String::new()),
        ] {
            let path = dir.path().join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        dir
    }

    #[test]
    fn a_test_outside_its_crate_but_inside_the_root_names_its_own_directory() {
        let dir = member_with_test_at("../shared/it.rs");
        fs::create_dir_all(dir.path().join("shared")).unwrap();
        fs::write(dir.path().join("shared/it.rs"), "").unwrap();
        assert_eq!(
            component_path(&dir, "member.tests").as_deref(),
            Some("shared")
        );
    }

    #[test]
    fn a_test_outside_the_surveyed_root_leaves_the_component_at_its_crate() {
        // A sibling temp dir: the common directory is above the root.
        let elsewhere = tempfile::tempdir().unwrap();
        fs::write(elsewhere.path().join("it.rs"), "").unwrap();
        let dir = member_with_test_at(&format!(
            "../../{}/it.rs",
            elsewhere.path().file_name().unwrap().to_str().unwrap()
        ));
        assert_eq!(
            component_path(&dir, "member.tests").as_deref(),
            Some("member")
        );
    }

    #[test]
    fn a_missing_root_is_an_io_error_naming_it() {
        match analyze(Path::new("/no/such/root"), &RustConfig::default()) {
            Err(RustFrontendError::Io { path, .. }) => {
                assert_eq!(path, PathBuf::from("/no/such/root"))
            }
            other => panic!("expected Io, got {other:?}"),
        }
    }
}
