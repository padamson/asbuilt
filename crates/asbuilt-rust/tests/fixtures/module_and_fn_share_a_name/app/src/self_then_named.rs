//! Imports the module `x` alone, then the function `x` by name, and calls
//! the function and into the module.

use dep::x::{self};
use dep::inner::x;

pub fn call() {
    x();
    x::thing();
}
