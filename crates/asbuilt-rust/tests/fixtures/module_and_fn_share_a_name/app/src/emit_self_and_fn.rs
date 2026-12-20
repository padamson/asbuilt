//! Imports the module `emit` alone and the function `emit` in one group,
//! and calls the function with the module's `Options`.

use dep::emit::{self, emit};

pub fn run() {
    emit(emit::Options);
}
