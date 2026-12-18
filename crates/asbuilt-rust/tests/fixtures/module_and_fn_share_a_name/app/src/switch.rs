//! Calls a backend that a feature switches.

#[cfg(feature = "a")]
mod backend;
#[cfg(not(feature = "a"))]
use crate::fallback as backend;

pub fn run() {
    backend::go();
}
