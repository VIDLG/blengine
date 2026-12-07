//! Embeds the built dashboard (`frontends/dashboard/dist`) into the sample CLI binary.
//!
//! The SPA is a **build-time** dependency of this front end only: the library
//! (`bleng-server`) embeds no UI, and the daemon never runs Node. The assets are
//! produced by `npm run build` in `frontends/dashboard` (or `just desktop::web`).
//!
//! When `dist` is absent — a plain `cargo build` without a UI build — the generated table
//! is empty, so the daemon serves its built-in placeholder page and still starts. That
//! keeps `cargo build`/`cargo test` free of any Node toolchain.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

const PLACEHOLDER: &str = r##"<!doctype html>
<html lang="en">
  <head>
    <meta charset="utf-8" />
    <title>bleng-desktop daemon</title>
  </head>
  <body>
    <h1>Dashboard not built</h1>
    <p>The daemon is running, but its front end was not compiled into this binary.</p>
    <p>Build it and rebuild the daemon:</p>
    <pre>cd frontends/dashboard &amp;&amp; pnpm install &amp;&amp; pnpm run build</pre>
    <p>or, from the repository root, <code>pixi run just desktop::web</code>.</p>
    <p>
      The protocol endpoint at <code>/ws</code> works regardless: this page is the only
      thing missing, and any client that speaks the typed protocol can use it.
    </p>
  </body>
</html>
"##;

fn main() {
    let manifest = PathBuf::from(
        std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR is set by cargo"),
    );
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR is set by cargo"));
    // `examples/desktop/cli` -> `frontends/dashboard/dist`
    let dist = manifest.join("../../../frontends/dashboard/dist");

    println!("cargo:rerun-if-changed={}", dist.display());
    println!("cargo:rerun-if-changed=build.rs");

    let mut assets = Vec::new();
    if dist.is_dir() {
        collect(&dist, &dist, &mut assets);
    }
    assets.sort_by(|left, right| left.0.cmp(&right.0));

    let index = assets.iter().find(|(path, _)| path == "index.html");
    // The CSP has `style-src 'self'` and no `unsafe-inline`, so an inline `<style>` in the
    // built document would be dropped at runtime. The dashboard build externalizes
    // Astryx's layer-order statement into the linked stylesheet; assert here so the
    // regression fails the build instead of silently restyling a browser.
    if let Some((_, path)) = index {
        let document = std::fs::read(path).expect("read the built index.html");
        let text = String::from_utf8_lossy(&document);
        assert!(
            !text.contains("<style"),
            "the built index.html carries an inline <style>, which the daemon's CSP \
             (style-src 'self', no unsafe-inline) would drop; keep assets external"
        );
    }

    let mut generated = String::new();
    match index {
        Some((_, path)) => {
            writeln!(
                generated,
                "pub(crate) fn index() -> &'static [u8] {{\n    include_bytes!({path:?})\n}}",
            )
            .expect("write generated code");
        }
        None => {
            let placeholder = out_dir.join("placeholder.html");
            std::fs::write(&placeholder, PLACEHOLDER).expect("write the placeholder page");
            writeln!(
                generated,
                "pub(crate) fn index() -> &'static [u8] {{\n    include_bytes!({:?})\n}}",
                placeholder,
            )
            .expect("write generated code");
        }
    }

    if assets.is_empty() {
        writeln!(
            generated,
            "pub(crate) fn lookup(_path: &str) -> Option<(&'static str, &'static [u8])> {{\n    None\n}}"
        )
        .expect("write generated code");
    } else {
        writeln!(
            generated,
            "pub(crate) fn lookup(path: &str) -> Option<(&'static str, &'static [u8])> {{\n    match path {{"
        )
        .expect("write generated code");
        for (relative, absolute) in &assets {
            writeln!(
                generated,
                "        {relative:?} => Some(({:?}, include_bytes!({absolute:?}))),",
                mime_for(relative),
            )
            .expect("write generated code");
        }
        writeln!(generated, "        _ => None,\n    }}\n}}").expect("write generated code");
    }

    std::fs::write(out_dir.join("assets.rs"), generated).expect("write the asset table");
}

fn collect(root: &Path, directory: &Path, assets: &mut Vec<(String, PathBuf)>) {
    let entries = match std::fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) => panic!("cannot read {}: {error}", directory.display()),
    };
    for entry in entries {
        let path = entry.expect("read a directory entry").path();
        if path.is_dir() {
            println!("cargo:rerun-if-changed={}", path.display());
            collect(root, &path, assets);
            continue;
        }
        let relative = path
            .strip_prefix(root)
            .expect("walked paths stay under dist")
            .to_string_lossy()
            .replace('\\', "/");
        if relative == "ui-build.json" {
            continue;
        }
        println!("cargo:rerun-if-changed={}", path.display());
        assets.push((relative, path));
    }
}

fn mime_for(path: &str) -> &'static str {
    let extension = path.rsplit('.').next().unwrap_or_default();
    match extension {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" | "map" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "ico" => "image/x-icon",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}
