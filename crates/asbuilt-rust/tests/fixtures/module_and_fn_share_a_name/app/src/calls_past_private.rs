//! Calls `shared` through two globs, the first of which keeps it private.

use dep::helpers::*;
use dep::other::*;

pub fn call() {
    shared();
}
