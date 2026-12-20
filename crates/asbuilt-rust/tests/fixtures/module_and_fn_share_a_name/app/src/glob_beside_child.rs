//! Calls the function `tool`, brought in by a glob, beside a child module
//! `tool`.

pub mod tool;

use dep::helpers::*;

pub fn run() {
    tool();
}
