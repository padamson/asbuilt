//! Imports the function `x` by name, then the module `x` alone, and calls
//! the function and into the module.

use dep::inner::x;
use dep::x::{self};

pub fn call() {
    x();
    x::thing();
}
