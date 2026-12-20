//! Imports the module `x` alone and calls the function `x` a glob brings
//! in.

use dep::other::*;
#[allow(unused_imports)]
use dep::x::{self};

pub fn call() {
    x();
}
