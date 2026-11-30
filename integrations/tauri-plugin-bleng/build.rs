//! Generates the ACL for this plugin from `commands.txt`.
//!
//! Tauri turns each command name into an `allow-<command>` / `deny-<command>` permission (with
//! `_` replaced by `-`), a schema and reference docs. Both this script and the crate's own
//! `COMMAND_LIST` read `commands.txt`, so the ACL and the runtime surface cannot drift from each
//! other: adding a command is one line, and a command without a permission fails at invoke time
//! instead of silently doing nothing.

fn main() {
    let path = std::path::Path::new("commands.txt");
    println!("cargo:rerun-if-changed={}", path.display());
    // The plugin builder wants `&'static` names; a build script can simply leak the text.
    let contents: &'static str = Box::leak(
        std::fs::read_to_string(path)
            .unwrap_or_else(|error| panic!("cannot read {}: {error}", path.display()))
            .into_boxed_str(),
    );
    let commands: Vec<&'static str> = contents
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .collect();
    assert!(
        !commands.is_empty(),
        "{} must list at least one command",
        path.display()
    );
    tauri_plugin::Builder::new(&commands).build();
}
