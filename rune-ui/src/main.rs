//! Native desktop entry (and headless tooling in debug builds:
//! `cargo run -- --snap usage.png --scene usage --settle`).

#![forbid(unsafe_code)]

fn main() {
    cpamc_ui::start();
}
