"""Offline checks for the macOS CLI packaging and cross-host verification path."""

import io
import json
import subprocess
import tarfile
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from tools.packaging import dist
from tools.tests.packaging.release_fixtures import write_release_cli

VERSION = "1.2.3"
ROOT = "bleng-desktop-1.2.3-macos-arm64"
ARCHIVE = ROOT + ".tar.gz"


class DesktopCliTests(unittest.TestCase):
    def setUp(self) -> None:
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.binary = write_release_cli(self.root, VERSION)
        self.dist = self.root / "dist"
        self.directory = self.dist / "bleng-desktop" / VERSION
        self.enterContext(patch.object(dist, "_default_version", return_value=VERSION))
        self.run = self.enterContext(patch.object(subprocess, "run"))
        self.run.side_effect = self.probe

    @staticmethod
    def probe(command, **kwargs):
        info = {"name": "bleng-desktop", "version": VERSION}
        reply = json.dumps({"jsonrpc": "2.0", "id": 1, "result": {"serverInfo": info}})
        return subprocess.CompletedProcess(
            command, 0, "--backend" if "--help" in command else reply
        )

    def test_stages_deterministically_and_never_runs_downloaded_cli(self) -> None:
        args = ["desktop-cli", "--binary", str(self.binary), "--dist", str(self.dist)]
        self.assertEqual(dist.main(args), 0)
        first = (self.directory / ARCHIVE).read_bytes()
        self.assertEqual(self.run.call_args.args[0][1:], ["mcp", "--backend", "fake"])
        self.assertEqual(dist.main(args), 0)
        self.run.reset_mock()
        release = dist.build_release(self.dist)
        self.assertEqual((release / ARCHIVE).read_bytes(), first)
        index = json.loads((release / "release.json").read_bytes())
        (entry,) = index["assets"]
        self.assertEqual(entry["asset"], ARCHIVE)
        self.assertEqual(entry["binary_sha256"], dist.sha256(self.binary))
        self.assertEqual(entry["features"], ["apple-backend"])
        with tarfile.open(release / ARCHIVE) as archive:
            self.assertEqual(
                set(archive.getnames()),
                {
                    f"{ROOT}/{name}"
                    for name in (
                        "bleng-desktop",
                        "LICENSE",
                        "README.md",
                        "manifest.json",
                    )
                },
            )
            self.assertEqual(archive.getmember(f"{ROOT}/bleng-desktop").mode, 0o755)
            self.assertEqual(
                archive.extractfile(f"{ROOT}/LICENSE").read(),
                (dist.PROJECT_ROOT / "LICENSE").read_bytes(),
            )
            readme = archive.extractfile(f"{ROOT}/README.md").read().decode()
            for text in (
                "`./bleng-desktop mcp`",
                "native Apple backend by default",
                "`ble_info`",
                "`ble_status`",
                "`ble_close`",
                "`--allow-scan`",
                "`--allow-service UUID`",
                "`--allow-write`",
                "`--allow-subscribe`",
                "`mcp --backend fake`",
            ):
                self.assertIn(text, readme)
            inner = json.load(archive.extractfile(f"{ROOT}/manifest.json"))
            self.assertEqual(inner["version"], VERSION)
            self.assertEqual(inner["binary_sha256"], entry["binary_sha256"])
            self.assertNotIn("source", inner)
        self.assertEqual(dist.stale_package(self.directory), ("fresh", []))
        self.binary.write_bytes(b"changed")
        self.assertEqual(dist.stale_package(self.directory)[0], "stale")
        self.binary.unlink()
        self.assertEqual(dist.stale_package(self.directory)[0], "unverifiable")
        self.assertEqual(dist.verify_release(self.dist)["assets"], 1)
        self.run.assert_not_called()

    def test_refuses_wrong_or_unsafe_input_before_execution(self) -> None:
        original = self.binary.read_bytes()
        bad_platform = write_release_cli(self.root, VERSION, platform=2).read_bytes()
        for payload in (
            b"not a Mach-O",
            original[:40],
            original[:4] + b"\x07" + original[5:],
            bad_platform,
            original.replace(b"CoreBluetooth", b"NoAppleDriver"),
            original.replace(b"1.2.3", b"0.0.1"),
        ):
            with self.subTest(payload=payload[:12]):
                self.binary.write_bytes(payload)
                with self.assertRaises(dist.PackageError):
                    dist.package_desktop_cli(self.binary, self.dist)
        self.binary.write_bytes(original)
        self.binary.chmod(0o644)
        with self.assertRaises(dist.PackageError):
            dist.package_desktop_cli(self.binary, self.dist)
        self.binary.chmod(0o755)
        link = self.root / "link"
        link.symlink_to(self.binary)
        for path in (link, self.root / "absent"):
            with self.assertRaises(dist.PackageError):
                dist.package_desktop_cli(path, self.dist)
        self.run.assert_not_called()

    def test_rejects_current_and_legacy_dev_tools_before_execution(self) -> None:
        original = self.binary.read_bytes()
        for marker in (
            b"test_list_scenes",
            b"fixture_list_profiles",
            b"evidence_list_runs",
            b"evidence_verify",
            b"evidence_compare",
            b"test_run",
            b"test_list_jobs",
            b"test_job_status",
            b"test_cancel_job",
            b"lab_list_scenes",
            b"lab_list_profiles",
            b"lab_list_runs",
            b"lab_verify_evidence",
            b"lab_compare_runs",
            b"lab_run_offline",
            b"lab_list_jobs",
            b"lab_job_status",
            b"lab_cancel_job",
        ):
            with self.subTest(marker=marker):
                self.binary.write_bytes(original + marker)
                with self.assertRaisesRegex(dist.PackageError, "developer MCP tools"):
                    dist.package_desktop_cli(self.binary, self.dist)
        self.run.assert_not_called()

    def test_probe_must_confirm_version_and_no_lab_before_replacing_package(
        self,
    ) -> None:
        dist.package_desktop_cli(self.binary, self.dist)
        first = (self.directory / ARCHIVE).read_bytes()
        self.binary.write_bytes(self.binary.read_bytes() + b"second")
        valid_reply = self.probe(["mcp", "--backend", "fake"]).stdout
        for help_text, reply in (
            ("--backend --lab-catalog", valid_reply),
            ("--backend test_list_scenes", valid_reply),
            ("--backend lab_run_offline", valid_reply),
            (
                "--backend",
                '{"result":{"serverInfo":{"name":"bleng-desktop","version":"1.2.30"}}}',
            ),
            ("--backend", "not JSON"),
        ):
            self.run.side_effect = [
                subprocess.CompletedProcess([], 0, text) for text in (help_text, reply)
            ]
            with self.assertRaises(dist.PackageError):
                dist.package_desktop_cli(self.binary, self.dist)
            self.assertEqual((self.directory / ARCHIVE).read_bytes(), first)

    def test_rehashed_archive_still_requires_exact_members_modes_and_inner_manifest(
        self,
    ) -> None:
        dist.package_desktop_cli(self.binary, self.dist)
        release = dist.build_release(self.dist)
        asset = release / ARCHIVE
        with tarfile.open(asset) as archive:
            files = {m.name: archive.extractfile(m).read() for m in archive}
        for fault in (
            "mode",
            "symlink",
            "extra",
            "duplicate",
            "binary",
            "manifest",
            "readme",
        ):
            with self.subTest(fault=fault):
                with tarfile.open(asset, "w:gz") as archive:
                    for name, data in files.items():
                        member = tarfile.TarInfo(name)
                        if name.endswith("/bleng-desktop"):
                            member.mode = 0o644 if fault == "mode" else 0o755
                            if fault == "binary":
                                data += b"changed"
                            if fault == "symlink":
                                member.type = tarfile.SYMTYPE
                                member.linkname = "../outside"
                                data = b""
                        if fault == "manifest" and name.endswith("manifest.json"):
                            data = data.replace(b"arm64", b"x86_64")
                        if fault == "readme" and name.endswith("README.md"):
                            continue
                        member.size = len(data)
                        archive.addfile(member, io.BytesIO(data))
                    if fault in ("extra", "duplicate"):
                        name = "../extra" if fault == "extra" else "LICENSE"
                        extra = tarfile.TarInfo(f"{ROOT}/{name}")
                        extra.size = 1
                        archive.addfile(extra, io.BytesIO(b"x"))
                index_path = release / "release.json"
                index = json.loads(index_path.read_bytes())
                index["assets"][0].update(
                    sha256=dist.sha256(asset), bytes=asset.stat().st_size
                )
                index_path.write_text(json.dumps(index), "utf-8")
                (release / "SHA256SUMS").write_text(
                    "".join(
                        f"{dist.sha256(p)}  {p.name}\n" for p in (asset, index_path)
                    ),
                    "utf-8",
                )
                with self.assertRaisesRegex(
                    dist.PackageError, "CLI (archive member|manifest|binary)"
                ):
                    dist.verify_release(self.dist)

    def test_partial_export_cannot_skip_staged_hash_check(self) -> None:
        dist.package_desktop_cli(self.binary, self.dist)
        release = dist.build_release(self.dist)
        (self.directory / ARCHIVE).write_bytes(b"damaged")
        with self.assertRaisesRegex(dist.PackageError, "sha256"):
            dist.build_release(self.dist)
        self.assertTrue((release / ARCHIVE).is_file())
        with self.assertRaisesRegex(dist.PackageError, "sha256"):
            dist.verify_release(self.dist)
