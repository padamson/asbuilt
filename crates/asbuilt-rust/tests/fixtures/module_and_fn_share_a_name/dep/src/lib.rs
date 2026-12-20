//! Modules that share a name with a function, a macro, or a function
//! from outside the crate.

pub mod config;
pub mod emit;
pub mod error;
pub mod helpers;
pub mod inner;
pub mod other;
pub mod spawn;
pub mod tool;
pub mod x;
pub use emit::{Options, emit};
pub use helpers::*;
pub use inner::x;
pub use std::mem::drop as spawn;

#[allow(unused_macros)]
macro_rules! error {
    () => {};
}

pub fn setup() {
    fn config() {}
    config();
}
