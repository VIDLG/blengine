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
    // The plugin builder wants `&'static` names; a build script is a short-lived process, so
    // leaking the file contents is how one hands it names that outlive the read.
    let contents: &'static str = String::leak(
        std::fs::read_to_string(path)
            .unwrap_or_else(|error| panic!("cannot read {}: {error}", path.display())),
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
    // `android/` is the plugin's Kotlin half. Emitting its path makes the consuming app's
    // `tauri-build` include it as a Gradle subproject, so an integrator writes no Gradle code.
    tauri_plugin::Builder::new(&commands)
        .android_path("android")
        .build();
}
