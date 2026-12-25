"""Verify the bilingual GitHub Pages homepage builder."""

from __future__ import annotations

import re
import tempfile
import unittest
from pathlib import Path

from tools import pages_site
from tools.packaging.release_assets import ARCHIVES


class PagesSiteTests(unittest.TestCase):
    def test_release_grid_uses_the_exported_archive_names(self) -> None:
        for version, label in (("0.3.0", "x.y.z"), ("1.2.3", "1.2.3")):
            with self.subTest(version=version):
                page = pages_site.render_index_html(version, has_typedoc=False)
                grid = page.split('id="releases"', 1)[1].split("</section>", 1)[0]
                self.assertCountEqual(
                    re.findall(r"<code>([^<]+(?:\.tgz|\.tar\.gz|\.zip))</code>", grid),
                    [a.filename(label) for a in ARCHIVES],
                )
                self.assertIn(f"/releases/tag/v{version}", page)
                self.assertIn("tauri-plugin-bleng", grid)
                self.assertNotIn("-pods", grid)
                if version == "0.3.0":
                    self.assertIn("下一版", grid)
                    self.assertNotIn("tauri-bleng-0.3.0.tgz", grid)

    def test_builds_bilingual_homepage_without_external_cdn_links(self) -> None:
        with tempfile.TemporaryDirectory() as scratch:
            out = Path(scratch) / "site"
            typedoc = Path(scratch) / "typedoc"
            typedoc.mkdir()
            (typedoc / "index.html").write_text("<h1>TypeDoc</h1>\n", encoding="utf-8")

            built = pages_site.build_site(out, typedoc_dir=typedoc)
            self.assertEqual(built, out)
            self.assertTrue((out / ".nojekyll").is_file())
            self.assertTrue((out / "styles.css").is_file())
            self.assertTrue((out / "app.js").is_file())
            self.assertTrue((out / "api" / "react-native" / "index.html").is_file())

            html_text = (out / "index.html").read_text(encoding="utf-8")
            version = pages_site.read_version()
            self.assertIn(f"v{version}", html_text)
            self.assertIn("./api/react-native/index.html", html_text)
            for surface in ("React Native", "Flutter", "Tauri 2", "bleng-desktop"):
                self.assertIn(surface, html_text)
            for idiomatic in (
                "BlengScanOptions",
                "BlengOperationException",
                "bleng.run(",
                "Uint8Array",
                "Uint8List",
            ):
                self.assertIn(idiomatic, html_text)
            for retired in ("BluetoothUuid", ".stop?.wait", ".connect?.wait"):
                self.assertNotIn(retired, html_text)
            self.assertIn("i18n-en", html_text)
            self.assertIn("i18n-zh", html_text)
            # Every link except github.com must be self-hosted (zero external font/script CDNs).
            for forbidden in (
                "fonts.googleapis.com",
                "unpkg.com",
                "jsdelivr.net",
                "cdnjs",
            ):
                self.assertNotIn(forbidden, html_text)
                self.assertNotIn(
                    forbidden, (out / "styles.css").read_text(encoding="utf-8")
                )
            self.assertNotIn("`nrfix`", html_text)
            self.assertIn("<code>nrfix</code>", html_text)
            self.assertIn("data-label", (out / "app.js").read_text(encoding="utf-8"))

    def test_build_site_refuses_symlink_or_nested_typedoc_out_dir(self) -> None:
        with tempfile.TemporaryDirectory() as scratch:
            root = Path(scratch)
            target = root / "real"
            target.mkdir()
            link = root / "link"
            link.symlink_to(target)
            with self.assertRaisesRegex(ValueError, "symlink"):
                pages_site.build_site(link, typedoc_dir=None)
            with self.assertRaisesRegex(ValueError, "inside out_dir"):
                pages_site.build_site(target, typedoc_dir=target / "api")
            with self.assertRaisesRegex(ValueError, "inside typedoc_dir"):
                pages_site.build_site(target / "nested", typedoc_dir=target)
            repo_root = target / "repo"
            repo_root.mkdir()
            (repo_root / "VERSION").write_text("0.5.2\n", encoding="utf-8")
            with self.assertRaisesRegex(ValueError, "protected directory"):
                pages_site.build_site(target, typedoc_dir=None, root=repo_root)

            # `<symlink>/<subdir>/..` and symlinked parent must be rejected without wiping target.
            (target / "sub").mkdir()
            sentinel = target / "keep.txt"
            sentinel.write_text("safe", encoding="utf-8")
            with self.assertRaisesRegex(ValueError, "traversal"):
                pages_site.build_site(link / "sub" / "..", typedoc_dir=None)
            with self.assertRaisesRegex(ValueError, "symlinked parent"):
                pages_site.build_site(link / "nested", typedoc_dir=None)
            self.assertTrue(sentinel.is_file())

            # Symlinked typedoc_dir and symlinks inside typedoc_dir must fail before wiping out_dir.
            existing_out = root / "existing_site"
            existing_out.mkdir()
            existing_marker = existing_out / "index.html"
            existing_marker.write_text("keep", encoding="utf-8")
            with self.assertRaisesRegex(ValueError, "symlink"):
                pages_site.build_site(existing_out, typedoc_dir=link)
            typedoc = root / "typedoc_with_link"
            typedoc.mkdir()
            (typedoc / "loop").symlink_to(existing_out)
            with self.assertRaisesRegex(ValueError, "symlink inside typedoc_dir"):
                pages_site.build_site(existing_out, typedoc_dir=typedoc)
            self.assertEqual(existing_marker.read_text(encoding="utf-8"), "keep")

            # Path(".") / Path("") must fail closed without touching CWD.
            for dot_path in (Path("."), Path("")):
                with self.assertRaisesRegex(ValueError, "current working directory"):
                    pages_site.build_site(dot_path, typedoc_dir=None)


if __name__ == "__main__":
    unittest.main()
