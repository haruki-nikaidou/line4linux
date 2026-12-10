//! `sqlx::migrate!` embeds `migrations/` at compile time; a new file alone does not trigger a
//! rebuild without this (docs/src/prepare/linux-platform.md §4.3).

fn main() {
    println!("cargo:rerun-if-changed=migrations");
}
