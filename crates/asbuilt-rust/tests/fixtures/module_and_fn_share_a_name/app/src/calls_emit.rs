//! Calls the function `emit`, re-exported from the module `emit`.

use dep::{Options, emit};

pub fn run() {
    emit(Options);
}
