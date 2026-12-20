//! Imports names from `dep` that are both a module and something else.

pub mod calls_emit;
pub mod calls_fn;
pub mod calls_glob_fn;
pub mod calls_module;
pub mod calls_past_private;
pub mod calls_through_glob;
pub mod emit_self_and_fn;
pub mod facade;
pub mod facade_of_self;
pub mod fallback;
pub mod glob_beside_child;
pub mod imports_self;
pub mod named_then_self;
pub mod reexports_beside_std;
pub mod reexports_glob_fn;
pub mod reexports_self_beside_fn;
pub mod reexports_shadowed;
pub mod self_beside_glob;
pub mod self_then_named;
pub mod switch;
