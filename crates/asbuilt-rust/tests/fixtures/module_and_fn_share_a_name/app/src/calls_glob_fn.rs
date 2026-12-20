//! Calls the function `tool`, which `dep` brings in by a glob beside its
//! module `tool`.

pub fn run() {
    dep::tool();
}
