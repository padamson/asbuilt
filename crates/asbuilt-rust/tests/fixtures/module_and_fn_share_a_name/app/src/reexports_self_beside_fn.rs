//! Re-exports the module `x` alone, beside a private import of the
//! function `x`.

pub use dep::x::{self};
use dep::inner::x;

pub fn call() {
    x();
}
