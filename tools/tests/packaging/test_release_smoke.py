"""Exercise development and release npm consumers with synthetic archives and no pnpm."""

import json
import os
import plistlib
import subprocess
import tarfile
import tempfile
import unittest
import zipfile
from pathlib import Path
from unittest.mock import patch

from tools.packaging import android_aar, desktop_cli, dist, release_smoke
from tools.tests.packaging.release_fixtures import (
    write_release_android,
    write_release_apple,
    write_release_cli,
)
from tools.tests.support.packaging import read_tar_text, write_tarball

RN = "@blengine/react-native-bleng"
TAURI = "@blengine/tauri-bleng"
RN_ARCHIVE = "react-native-bleng-1.2.3.tgz"
TAURI_ARCHIVE = "tauri-bleng-1.2.3.tgz"


class ReleaseSmokeTests(unittest.TestCase):
    def setUp(self) -> None:
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.enterContext(
            patch.object(dist, "git_revision", return_value=(None, False))
        )
        self.run_pnpm = self.enterContext(patch.object(subprocess, "run"))
        self.run_pnpm.side_effect = self.install

    def install(self, cmd, *, cwd, **kwargs):
        if cmd[1] != "install":
            return
        self.assertFalse((cwd / "node_modules").exists())
        self.assertFalse((cwd / "pnpm-lock.yaml").exists())
        deps = json.loads((cwd / "package.json").read_text("utf-8"))["dependencies"]
        for name in release_smoke.PACKAGES:
            tarball = cwd / deps[name].removeprefix("file:")
            with tarfile.open(tarball) as archive:
                installed = cwd / "node_modules" / name
                archive.extractall(installed.parent / "unpack", filter="data")
                (installed.parent / "unpack/package").rename(installed)

    def pack_npm(self, name: str, index: int) -> Path:
        directory = self.root / name / "1.2.3"
        directory.mkdir(parents=True)
        tarball = directory / f"published-{index}.tgz"
        main = "src/index.ts" if name == RN else "index.ts"
        package = {"name": name, "version": "1.2.3", "main": main}
        files = {
            "package.json": json.dumps(package),
            "LICENSE": "MIT\n",
            main: f"// {name}\n",
        }
        if name == RN:
            source = dist.PROJECT_ROOT / "integrations/react-native-bleng/Package.swift"
            files["Package.swift"] = source.read_text("utf-8")
        write_tarball(tarball, files)
        manifest = {
            **package,
            "kind": "npm",
            "tarball": tarball.name,
            "sha256": dist.sha256(tarball),
            "bytes": tarball.stat().st_size,
            "entries": len(files),
        }
        (directory / "manifest.json").write_text(json.dumps(manifest), "utf-8")
        return tarball

    def pack_apple(self, name: str = "bleng-apple") -> None:
        source = write_release_apple(
            Path(self.enterContext(tempfile.TemporaryDirectory()))
        )
        dist.package_swiftpm(source, self.root, name=name, version="1.2.3")

    def export(self, names=release_smoke.PACKAGES) -> Path:
        for i, name in enumerate(names):
            self.pack_npm(name, i)
        self.pack_apple()
        return dist.build_release(self.root)

    def test_linux_export_without_apple_requires_nonmobile_inputs(self) -> None:
        self.pack_npm(TAURI, 1)
        release = dist.build_release(self.root)
        self.assertEqual(dist.verify_release(self.root), {"releases": 1, "assets": 1})
        self.assertEqual(
            {p.name for p in release.iterdir()},
            {TAURI_ARCHIVE, "SHA256SUMS", "release.json", "RELEASE.md"},
        )
        with self.assertRaisesRegex(dist.PackageError, "missing="):
            dist.build_release(self.root, complete=True)
        with self.assertRaisesRegex(dist.PackageError, "missing="):
            dist.verify_release(self.root, complete=True)
        self.assertEqual(dist.stale_release(self.root), ("fresh", []))

        self.pack_npm(RN, 2)
        with self.assertRaisesRegex(dist.PackageError, "XCFramework ZIP, found 0"):
            dist.build_release(self.root)

    def test_rn_release_rewrites_only_the_exported_swift_manifest(self) -> None:
        local = self.pack_npm(RN, 0)
        original = local.read_bytes()
        member = "package/Package.swift"
        path = 'path: "apple/BlengFfiNative.xcframework"'
        self.assertIn(path, read_tar_text(local, member))
        self.pack_apple()

        release = dist.build_release(self.root)
        dist.verify_release(self.root)
        # A temporary rebuild directory has no version in its own name.
        self.assertEqual(dist.stale_release(self.root), ("fresh", []))
        archive = release / RN_ARCHIVE
        self.assertFalse((release / local.name).exists())
        manifest = read_tar_text(archive, member)
        native = release / "BlengFfiNative-1.2.3.xcframework.zip"
        url = (
            f"https://github.com/VIDLG/blengine/releases/download/v1.2.3/{native.name}"
        )
        self.assertIn(f'url: "{url}"', manifest)
        self.assertIn(f'checksum: "{dist.sha256(native)}"', manifest)
        self.assertNotIn(path, manifest)
        self.assertEqual(local.read_bytes(), original)

        first = {p.name: p.read_bytes() for p in release.iterdir()}
        rebuilt = dist.build_release(self.root)
        self.assertEqual(first, {p.name: p.read_bytes() for p in rebuilt.iterdir()})
        self.assertEqual(local.read_bytes(), original)

    def test_rn_release_requires_exactly_one_native_zip(self) -> None:
        self.pack_npm(RN, 0)
        with self.assertRaises(dist.PackageError):
            dist.build_release(self.root)
        self.pack_apple()
        previous = dist.build_release(self.root)
        original = (previous / dist.RELEASE_INDEX).read_bytes()
        self.pack_apple("second-apple")
        with self.assertRaises(dist.PackageError):
            dist.build_release(self.root)
        self.assertEqual((previous / dist.RELEASE_INDEX).read_bytes(), original)

    def rehash(self, asset: Path) -> None:
        release = asset.parent
        index_file = release / dist.RELEASE_INDEX
        index = json.loads(index_file.read_text("utf-8"))
        entry = next(a for a in index["assets"] if a["asset"] == asset.name)
        entry.update(bytes=asset.stat().st_size, sha256=dist.sha256(asset))
        index_file.write_text(json.dumps(index), "utf-8")
        files = [release / a["asset"] for a in index["assets"]] + [index_file]
        (release / "SHA256SUMS").write_text(
            "".join(f"{dist.sha256(p)}  {p.name}\n" for p in files), "utf-8"
        )

    def test_rehashed_zip_still_has_to_match_the_swift_target(self) -> None:
        release = self.export()
        native = release / "BlengFfiNative-1.2.3.xcframework.zip"
        native.write_bytes(native.read_bytes() + b"replacement")
        self.rehash(native)
        with self.assertRaisesRegex(
            dist.PackageError, "does not reference the exported"
        ):
            dist.verify_release(self.root)

    def test_release_rejects_missing_or_thin_macos_slice_even_with_files(self) -> None:
        self.pack_apple()
        path = (
            self.root
            / "bleng-apple/1.2.3/swiftpm/BlengFfi/BlengFfiNative.xcframework/Info.plist"
        )
        info = plistlib.loads(path.read_bytes())
        libraries = info["AvailableLibraries"]
        macos = next(lib for lib in libraries if lib["SupportedPlatform"] == "macos")
        macos["SupportedArchitectures"] = ["arm64"]
        path.write_bytes(plistlib.dumps(info))
        with self.assertRaisesRegex(
            dist.PackageError, "invalid XCFramework slice macos"
        ):
            dist.build_release(self.root)
        libraries.remove(macos)
        path.write_bytes(plistlib.dumps(info))
        with self.assertRaisesRegex(
            dist.PackageError, "missing XCFramework slices.*macos"
        ):
            dist.build_release(self.root)

    def test_declared_slices_require_actual_libraries_before_and_after_export(
        self,
    ) -> None:
        self.pack_apple()
        release = dist.build_release(self.root)
        native = release / "BlengFfiNative-1.2.3.xcframework.zip"
        original = native.read_bytes()
        with zipfile.ZipFile(native) as archive:
            files = {name: archive.read(name) for name in archive.namelist()}
        for identifier in (
            "ios-arm64",
            "ios-arm64_x86_64-simulator",
            "macos-arm64_x86_64",
        ):
            with self.subTest(identifier=identifier):
                member = f"BlengFfiNative.xcframework/{identifier}/libfake.a"
                packed = self.root / "bleng-apple/1.2.3/swiftpm/BlengFfi" / member
                packed.unlink()
                with self.assertRaisesRegex(dist.PackageError, identifier):
                    dist.build_release(self.root)
                self.assertEqual(native.read_bytes(), original)
                packed.write_bytes(files[member])
                with zipfile.ZipFile(native, "w") as archive:
                    for name, data in files.items():
                        if name != member:
                            archive.writestr(name, data)
                self.rehash(native)
                with self.assertRaisesRegex(dist.PackageError, identifier):
                    dist.verify_release(self.root)
                native.write_bytes(original)
                self.rehash(native)

    def pack_flutter(self) -> Path:
        source = Path(self.enterContext(tempfile.TemporaryDirectory()))
        for required in dist.PUB_REQUIRED_FILES:
            file = source / required
            file.parent.mkdir(parents=True, exist_ok=True)
            file.write_text("fixture\n", "utf-8")
        (source / "pubspec.yaml").write_text(
            "name: flutter_bleng\nversion: 1.2.3\n", "utf-8"
        )
        local = (
            dist.PROJECT_ROOT
            / "integrations/flutter-bleng/ios/flutter_bleng/Package.swift"
        ).read_text("utf-8")
        for platform in ("ios", "macos"):
            root = source / platform / "flutter_bleng"
            (root / "Package.swift").write_text(local, "utf-8")
            stage = root / "apple/BlengFfiNative.xcframework"
            stage.mkdir(parents=True)
            (stage / "local").write_bytes(b"local")
        dist.package_pub(source, self.root)
        return source

    def pack_cli(self) -> None:
        source = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.enterContext(patch.object(dist, "_default_version", return_value="1.2.3"))
        with patch.object(desktop_cli, "_probe"):
            dist.package_desktop_cli(write_release_cli(source, "1.2.3"), self.root)

    def test_publication_requires_the_cli_in_addition_to_the_five_sdks(self) -> None:
        self.pack_flutter()
        self.export()
        repo = Path(self.enterContext(tempfile.TemporaryDirectory()))
        aar = write_release_android(repo, "1.2.3")
        self.enterContext(patch.object(android_aar, "BLENG_VERSION", "1.2.3"))
        self.enterContext(
            patch.object(android_aar, "ARTIFACT_PATH", aar.relative_to(repo))
        )
        dist.package_maven([repo], self.root)
        cli = "bleng-desktop-1.2.3-macos-arm64.tar.gz"
        release = dist.build_release(self.root)
        self.assertEqual(dist.verify_release(self.root)["assets"], 5)
        self.assertNotIn(cli, (release / "RELEASE.md").read_text("utf-8"))
        with self.assertRaisesRegex(dist.PackageError, cli):
            dist.build_release(self.root, complete=True)
        with self.assertRaisesRegex(dist.PackageError, cli):
            dist.verify_release(self.root, complete=True)
        self.pack_cli()
        release = dist.build_release(self.root, complete=True)
        self.assertEqual(
            {path.name for path in release.iterdir()},
            {
                RN_ARCHIVE,
                TAURI_ARCHIVE,
                "flutter_bleng-1.2.3.tar.gz",
                "bleng-android-maven-1.2.3.tar.gz",
                "BlengFfiNative-1.2.3.xcframework.zip",
                cli,
                "release.json",
                "SHA256SUMS",
                "RELEASE.md",
            },
        )
        self.assertEqual(dist.verify_release(self.root, complete=True)["assets"], 6)
        self.assertIn(
            f"{dist.sha256(release / cli)}  {cli}",
            (release / "SHA256SUMS").read_text("utf-8"),
        )
        report = (release / "RELEASE.md").read_text("utf-8")
        self.assertIn(f"tar xzf {cli}", report)
        self.assertIn("./bleng-desktop-1.2.3-macos-arm64/bleng-desktop --help", report)
        self.assertEqual(dist.stale_release(self.root), ("fresh", []))
        self.assertTrue(
            (self.root / "bleng-apple/1.2.3/swiftpm/BlengFfi/Package.swift").is_file()
        )
        # Even a freshly packed input can contain a stale Android SDK from an old checkout.
        previous = (release / "SHA256SUMS").read_bytes()
        aar.with_suffix(".module").write_text("{}", "utf-8")
        dist.package_maven([repo], self.root)
        with self.assertRaisesRegex(dist.PackageError, "Android release payload"):
            dist.build_release(self.root, complete=True)
        self.assertEqual((release / "SHA256SUMS").read_bytes(), previous)

    def test_release_table_describes_the_repacked_mobile_archives(self) -> None:
        self.pack_npm(RN, 0)
        self.pack_flutter()
        self.pack_apple()
        release = dist.build_release(self.root)
        lines = (release / "RELEASE.md").read_text("utf-8").splitlines()
        for name in (RN_ARCHIVE, "flutter_bleng-1.2.3.tar.gz"):
            with self.subTest(asset=name):
                asset = release / name
                with tarfile.open(asset) as archive:
                    expected = (
                        f"{asset.stat().st_size} B, {len(archive.getnames())} entries"
                    )
                row = next(line for line in lines if line.startswith(f"| `{name}` |"))
                self.assertIn(expected, row)

    def test_flutter_rehashed_archive_checks_each_manifest_anchor_and_stage(
        self,
    ) -> None:
        source = self.pack_flutter()
        self.pack_apple()
        release = dist.build_release(self.root)
        dist.verify_release(self.root)
        published = release / "flutter_bleng-1.2.3.tar.gz"
        unpacked = source / "unpacked"
        with tarfile.open(published) as archive:
            archive.extractall(unpacked, filter="data")
        package = unpacked / "flutter_bleng"
        for platform in ("ios", "macos"):
            root = package / platform / "flutter_bleng"
            self.assertFalse((root / "apple").exists())
            manifest = root / "Package.swift"
            local = (source / platform / "flutter_bleng/Package.swift").read_text(
                "utf-8"
            )
            remote = manifest.read_text("utf-8")
            self.assertNotIn("apple/BlengFfiNative.xcframework", remote)
            anchor = root / "Sources/CBlengFfiAnchor/bleng_ffi_anchor.c"
            stage = root / "apple/BlengFfiNative.xcframework/local"
            checksum = dist.sha256(release / "BlengFfiNative-1.2.3.xcframework.zip")
            for file, change in (
                (manifest, local),
                (manifest, remote.replace("github.com", "example.invalid")),
                (manifest, remote.replace(checksum, "0" * 64)),
                (anchor, None),
                (stage, "local"),
            ):
                with self.subTest(platform=platform, file=file.name):
                    original = file.read_bytes() if file.exists() else None
                    if change is None:
                        file.unlink()
                    else:
                        file.parent.mkdir(parents=True, exist_ok=True)
                        file.write_text(change, "utf-8")
                    dist._deterministic_tarball(package, published)
                    self.rehash(published)
                    with self.assertRaisesRegex(
                        dist.PackageError, f"{platform}/flutter_bleng"
                    ):
                        dist.verify_release(self.root)
                    if original is not None:
                        file.write_bytes(original)
                    else:
                        file.unlink()
                        file.parent.rmdir()
                        file.parent.parent.rmdir()

    def test_only_exported_bytes_and_isolated_host_are_used(self) -> None:
        release = self.export()
        for name in release_smoke.PACKAGES:
            for packed in (self.root / name / "1.2.3").glob("*.tgz"):
                packed.write_bytes(b"not the release")

        def inspect(cmd, *, cwd, env, check):
            self.assertTrue(check)
            self.assertFalse(cwd.is_relative_to(dist.PROJECT_ROOT))
            self.assertNotIn("NODE_PATH", env)
            self.assertNotIn("NODE_OPTIONS", env)
            self.assertNotIn("node_modules", env["PATH"])
            if cmd[1] != "install":
                return
            self.assertFalse((cwd / "node_modules").exists())
            self.assertFalse((cwd / "pnpm-lock.yaml").exists())
            self.assertTrue((cwd / "src/tauri-facade.test.ts").is_file())
            self.assertEqual(
                (cwd / "src/../../../../testkits/facade-contract.json").read_bytes(),
                (dist.PROJECT_ROOT / release_smoke.CONTRACT).read_bytes(),
            )
            package = json.loads((cwd / "package.json").read_text("utf-8"))
            self.assertEqual(set(package["scripts"]), {"typecheck", "test"})
            deps = package["dependencies"]
            for name, filename in ((RN, RN_ARCHIVE), (TAURI, TAURI_ARCHIVE)):
                self.assertEqual(
                    deps[name], f"file:../../../dist/{name}/1.2.3/{filename}"
                )
                target = cwd / deps[name].removeprefix("file:")
                self.assertEqual(target.read_bytes(), (release / filename).read_bytes())
            self.assertNotIn("@blengine/bleng-core", deps)
            self.assertFalse((cwd / "pnpm-workspace.yaml").exists())
            self.install(cmd, cwd=cwd)

        self.run_pnpm.side_effect = inspect
        with patch.dict(
            os.environ, NODE_PATH="checkout/node_modules", NODE_OPTIONS="-r x"
        ):
            release_smoke.smoke(self.root)
        self.assertEqual(
            [call.args[0] for call in self.run_pnpm.call_args_list],
            [
                ["pnpm", "install", "--offline", "--ignore-scripts"],
                ["pnpm", "run", "typecheck"],
                ["pnpm", "run", "test"],
            ],
        )
        self.assertFalse(self.run_pnpm.call_args.kwargs["cwd"].exists())

    def test_development_uses_bleng_dist_and_a_fresh_host_per_install(self) -> None:
        for index, name in enumerate(release_smoke.PACKAGES):
            self.pack_npm(name, index)
        hosts = []
        for mode, policy in (
            ("--allow-registry", "--prefer-offline"),
            ("--offline", "--offline"),
        ):
            with (
                patch.dict(os.environ, BLENG_DIST=str(self.root)),
                patch("sys.argv", ["smoke", "--development", mode]),
            ):
                self.assertEqual(release_smoke.main(), 0)
            install, typecheck, test = self.run_pnpm.call_args_list
            self.assertEqual(
                install.args[0], ["pnpm", "install", policy, "--ignore-scripts"]
            )
            self.assertEqual(typecheck.args[0], ["pnpm", "run", "typecheck"])
            self.assertEqual(test.args[0], ["pnpm", "run", "test"])
            host = install.kwargs["cwd"]
            self.assertFalse(host.is_relative_to(dist.PROJECT_ROOT))
            self.assertFalse(host.exists())
            hosts.append(host)
            self.run_pnpm.reset_mock()
        self.assertNotEqual(*hosts)

    def test_development_rejects_corrupt_archive_even_with_valid_export(self) -> None:
        self.export()
        packed = self.root / RN / "1.2.3/published-0.tgz"
        packed.write_bytes(b"corrupt")
        with self.assertRaisesRegex(dist.PackageError, "sha256"):
            release_smoke.smoke(self.root, development=True)
        self.run_pnpm.assert_not_called()

    def test_installed_entry_cannot_be_redirected(self) -> None:
        self.export()

        def redirect(cmd, *, cwd, **kwargs):
            self.install(cmd, cwd=cwd)
            path = cwd / "node_modules" / RN / "package.json"
            package = json.loads(path.read_text("utf-8"))
            package["main"] = "stale.ts"
            path.write_text(json.dumps(package), "utf-8")

        self.run_pnpm.side_effect = redirect
        with self.assertRaisesRegex(dist.PackageError, "package.json main differs"):
            release_smoke.smoke(self.root)
        self.run_pnpm.assert_called_once()

    def test_same_version_stale_installed_entry_stops_both_modes(self) -> None:
        self.export()
        for development in (True, False):
            for name in release_smoke.PACKAGES:
                with self.subTest(development=development, name=name):

                    def stale_install(cmd, *, cwd, package=name, **kwargs):
                        self.install(cmd, cwd=cwd)
                        main = "src/index.ts" if package == RN else "index.ts"
                        (cwd / "node_modules" / package / main).write_bytes(b"// stale")

                    self.run_pnpm.side_effect = stale_install
                    with self.assertRaisesRegex(
                        dist.PackageError, f"installed {name}/"
                    ):
                        release_smoke.smoke(self.root, development=development)
                    self.run_pnpm.assert_called_once()
                    self.assertFalse(self.run_pnpm.call_args.kwargs["cwd"].exists())
                    self.run_pnpm.reset_mock()

    def test_registry_is_opt_in_and_never_enables_scripts(self) -> None:
        self.export()
        with patch("sys.argv", ["smoke", "--dist", str(self.root), "--allow-registry"]):
            self.assertEqual(release_smoke.main(), 0)
        self.assertEqual(
            self.run_pnpm.call_args_list[0].args[0],
            ["pnpm", "install", "--ignore-scripts"],
        )

    def test_no_export_or_missing_package_never_falls_back(self) -> None:
        with self.assertRaises(dist.PackageError):
            release_smoke.smoke(self.root)
        self.export(release_smoke.PACKAGES[:-1])
        with self.assertRaisesRegex(dist.PackageError, "tauri-bleng"):
            release_smoke.smoke(self.root, allow_registry=True)
        self.run_pnpm.assert_not_called()

    def test_corrupt_export_stops_before_install(self) -> None:
        release = self.export()
        (release / RN_ARCHIVE).write_bytes(b"damaged")
        with self.assertRaises(dist.PackageError):
            release_smoke.smoke(self.root)
        self.run_pnpm.assert_not_called()

    def test_valid_checksums_cannot_hide_a_swapped_package(self) -> None:
        self.export()
        packed = self.root / TAURI / "1.2.3/published-1.tgz"
        wrong = {"name": "@blengine/other", "version": "1.2.3"}
        write_tarball(packed, {"package.json": json.dumps(wrong)})
        dist.build_release(self.root)
        with self.assertRaisesRegex(dist.PackageError, "package name"):
            release_smoke.smoke(self.root)
        self.run_pnpm.assert_not_called()

    def test_install_failure_is_terminal_and_cleans_up(self) -> None:
        self.export()
        self.run_pnpm.side_effect = subprocess.CalledProcessError(1, "pnpm")
        with self.assertRaises(subprocess.CalledProcessError):
            release_smoke.smoke(self.root)
        self.run_pnpm.assert_called_once()
        self.assertFalse(self.run_pnpm.call_args.kwargs["cwd"].exists())

    def test_verify_apple_zip_rejects_symlinks_stray_files_and_bad_headers(
        self,
    ) -> None:
        self.pack_apple()
        release = dist.build_release(self.root)
        native = release / "BlengFfiNative-1.2.3.xcframework.zip"
        original = native.read_bytes()
        with zipfile.ZipFile(native) as archive:
            files = {name: archive.read(name) for name in archive.namelist()}

        # 1. Stray un-namespaced Headers/module.modulemap fails closed.
        with zipfile.ZipFile(native, "w") as archive:
            for name, data in files.items():
                archive.writestr(name, data)
            archive.writestr(
                "BlengFfiNative.xcframework/ios-arm64/Headers/module.modulemap",
                "module collide {}\n",
            )
        self.rehash(native)
        with self.assertRaisesRegex(dist.PackageError, "XCFramework ZIP file mismatch"):
            dist.verify_release(self.root)

        # 2. Symlink member in XCFramework ZIP fails closed.
        with zipfile.ZipFile(native, "w") as archive:
            for name, data in files.items():
                archive.writestr(name, data)
            link = zipfile.ZipInfo("BlengFfiNative.xcframework/ios-arm64/link")
            link.external_attr = 0o120777 << 16
            archive.writestr(link, "/etc/passwd")
        self.rehash(native)
        with self.assertRaisesRegex(dist.PackageError, "symlink in XCFramework ZIP"):
            dist.verify_release(self.root)

        # 3. Missing HeadersPath in Info.plist fails closed.
        bad_info = plistlib.loads(files["BlengFfiNative.xcframework/Info.plist"])
        del bad_info["AvailableLibraries"][0]["HeadersPath"]
        with zipfile.ZipFile(native, "w") as archive:
            for name, data in files.items():
                payload = (
                    plistlib.dumps(bad_info)
                    if name == "BlengFfiNative.xcframework/Info.plist"
                    else data
                )
                archive.writestr(name, payload)
        self.rehash(native)
        with self.assertRaisesRegex(dist.PackageError, "invalid HeadersPath"):
            dist.verify_release(self.root)
        native.write_bytes(original)
        self.rehash(native)

    def test_verify_release_audits_exported_maven_and_npm_tarball_interiors(
        self,
    ) -> None:
        self.pack_flutter()
        self.export()
        repo = Path(self.enterContext(tempfile.TemporaryDirectory()))
        aar = write_release_android(repo, "1.2.3")
        self.enterContext(patch.object(android_aar, "BLENG_VERSION", "1.2.3"))
        self.enterContext(
            patch.object(android_aar, "ARTIFACT_PATH", aar.relative_to(repo))
        )
        dist.package_maven([repo], self.root)
        self.pack_cli()
        release = dist.build_release(self.root, complete=True)

        # Tamper Android Maven tarball interior with a corrupted .module and rehash release.json + SHA256SUMS.
        maven_asset = release / "bleng-android-maven-1.2.3.tar.gz"
        bad_repo = Path(self.enterContext(tempfile.TemporaryDirectory())) / "repo"
        bad_aar = write_release_android(bad_repo, "1.2.3")
        bad_aar.with_suffix(".module").write_text("{}", encoding="utf-8")
        dist._deterministic_tarball(bad_repo, maven_asset)
        self.rehash(maven_asset)
        with self.assertRaisesRegex(dist.PackageError, "Android release payload"):
            dist.verify_release(self.root, complete=True)

        # Non-canonical alias (`repo/./dev/...`) shadowing a tampered AAR must fail closed.
        with tarfile.open(maven_asset, "w:gz") as archive:
            import io as _io

            for name, payload in (
                (
                    "repo/dev/blengine/bleng/1.2.3/bleng-1.2.3.aar",
                    b"tampered",
                ),
                (
                    "repo/./dev/blengine/bleng/1.2.3/bleng-1.2.3.aar",
                    aar.read_bytes(),
                ),
            ):
                info = tarfile.TarInfo(name)
                info.size = len(payload)
                archive.addfile(info, _io.BytesIO(payload))
        self.rehash(maven_asset)
        with self.assertRaisesRegex(dist.PackageError, "invalid Maven tarball path"):
            dist.verify_release(self.root, complete=True)
