"""The fixture pin must survive a clean standalone checkout and same-version rebuilds."""

import hashlib
import shutil
import subprocess
import sys
import tempfile
import textwrap
import unittest
import zipfile
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

from tools import fixture_runtime as runtime


def _build_synthetic_native_wheel(
    directory: Path,
    *,
    tag: str,
    ext_name: str,
    ext_bytes: bytes,
) -> tuple[Path, str]:
    name = f"nrfix-0.3.0-{tag}.whl"
    staged = directory / name
    with zipfile.ZipFile(staged, "w") as archive:
        archive.writestr("nrfix/__init__.py", "from . import _native\n")
        archive.writestr(f"nrfix/{ext_name}", ext_bytes)
    digest = hashlib.sha256(staged.read_bytes()).hexdigest()
    dest = directory / "tests/peripherals/wheels" / digest / name
    dest.parent.mkdir(parents=True, exist_ok=True)
    shutil.move(staged, dest)
    return dest, digest


class CrossPlatformFixtureWheelTests(unittest.TestCase):
    def setUp(self):
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.repo = self.root / "checkout"
        self.repo.mkdir()

    def test_verify_all_target_wheels_passes_for_checked_in_repo(self):
        verified = runtime.verify_all_target_wheels()
        self.assertTrue(verified)
        for target_name, version, digest in verified:
            self.assertTrue(target_name)
            self.assertRegex(version, r"^\d+\.\d+\.\d+$")
            self.assertRegex(digest, r"^[0-9a-f]{64}$")

    def test_admission_rejects_preloaded_submodules_of_either_sdk(self):
        for name in ("nrfix.fixture", "nrftest.fixture"):
            with (
                self.subTest(name=name),
                patch.object(runtime, "sys", SimpleNamespace(modules={name: object()})),
                self.assertRaisesRegex(ValueError, "imported before RF runtime"),
                runtime.rf_runtime(),
            ):
                self.fail("preloaded fixture module admitted")

    def test_native_abi3_target_wheel_pin_is_verified_and_rejects_wrong_arch(self):
        target = runtime._host_pixi_target()
        self.assertIsNotNone(target)
        if sys.platform == "darwin":
            machine = runtime.platform.machine().lower()
            good_tag = f"cp312-abi3-macosx_11_0_{machine}"
            bad_tag = "cp312-abi3-macosx_11_0_" + (
                "x86_64" if machine == "arm64" else "arm64"
            )
            good_cpu = runtime._MACHO_CPU_BY_MACHINE[machine]
            bad_cpu = runtime._MACHO_CPU_BY_MACHINE[
                "x86_64" if machine == "arm64" else "arm64"
            ]
            ext_name = "_native.abi3.so"
            good_bytes = (
                b"\xcf\xfa\xed\xfe" + good_cpu.to_bytes(4, "little") + b"\x00" * 16
            )
            bad_bytes = (
                b"\xcf\xfa\xed\xfe" + bad_cpu.to_bytes(4, "little") + b"\x00" * 16
            )
        elif sys.platform.startswith("linux"):
            good_tag = "cp312-abi3-manylinux_2_17_x86_64"
            bad_tag = "cp312-abi3-macosx_11_0_arm64"
            ext_name = "_native.abi3.so"
            good_bytes = b"\x7fELF" + b"\x00" * 16
            bad_bytes = good_bytes
        else:
            good_tag = "cp312-abi3-win_amd64"
            bad_tag = "cp312-abi3-macosx_11_0_arm64"
            ext_name = "_native.pyd"
            good_bytes = b"MZ" + b"\x00" * 16
            bad_bytes = good_bytes

        good_wheel, good_digest = _build_synthetic_native_wheel(
            self.repo, tag=good_tag, ext_name=ext_name, ext_bytes=good_bytes
        )
        relative = good_wheel.relative_to(self.repo).as_posix()
        (self.repo / "pixi.toml").write_text(
            f'[target.{target}.pypi-dependencies]\nnrfix = {{ path = "{relative}" }}\n',
            encoding="utf-8",
        )
        self.assertEqual(
            runtime.pinned_wheel(self.repo), (good_wheel, "0.3.0", good_digest)
        )

        # Wrong platform/architecture wheel tag must be rejected.
        bad_tag_wheel, bad_tag_digest = _build_synthetic_native_wheel(
            self.repo, tag=bad_tag, ext_name=ext_name, ext_bytes=good_bytes
        )
        with self.assertRaisesRegex(ValueError, "does not match this host platform"):
            runtime.verify_wheel_file(bad_tag_wheel, bad_tag_digest)

        # On macOS, a wheel with a matching filename tag but wrong Mach-O CPU must fail.
        if sys.platform == "darwin":
            bad_cpu_wheel, bad_cpu_digest = _build_synthetic_native_wheel(
                self.repo, tag=good_tag, ext_name=ext_name, ext_bytes=bad_bytes
            )
            with self.assertRaisesRegex(ValueError, "architecture mismatch"):
                runtime.verify_wheel_file(bad_cpu_wheel, bad_cpu_digest)


@unittest.skipUnless(
    runtime.has_host_wheel(), "host platform has no pinned native nrfix wheel"
)
class FixtureRuntimeTests(unittest.TestCase):
    def setUp(self):
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.repo = self.root / "checkout"
        self.repo.mkdir()
        wheel, self.version, self.digest = runtime.pinned_wheel()
        self.wheel = self.repo / wheel.relative_to(runtime.ROOT)
        self.wheel.parent.mkdir(parents=True)
        shutil.copyfile(wheel, self.wheel)
        shutil.copyfile(runtime.ROOT / "pixi.toml", self.repo / "pixi.toml")

    def test_standalone_checkout_and_replaced_wheel(self):
        self.assertEqual(
            runtime.pinned_wheel(self.repo), (self.wheel, self.version, self.digest)
        )
        with zipfile.ZipFile(self.wheel, "a") as archive:
            archive.writestr("nrfix/unreviewed.py", "")
        with self.assertRaisesRegex(ValueError, "SHA-256 mismatch"):
            runtime.pinned_wheel(self.repo)

    def test_legacy_dependency_or_wheel_name_cannot_supply_the_pin(self):
        legacy = self.wheel.with_name(self.wheel.name.replace("nrfix-", "nrftest-"))
        shutil.copyfile(self.wheel, legacy)
        for package, wheel in (("nrftest", self.wheel), ("nrfix", legacy)):
            with self.subTest(package=package, wheel=wheel.name):
                relative = wheel.relative_to(self.repo).as_posix()
                (self.repo / "pixi.toml").write_text(
                    f'[pypi-dependencies]\n{package} = {{ path = "{relative}" }}\n',
                    encoding="utf-8",
                )
                with self.assertRaisesRegex(ValueError, "nrfix wheel"):
                    runtime.pinned_wheel(self.repo)

    def _python(self, source: str) -> subprocess.CompletedProcess[str]:
        result = subprocess.run(
            [sys.executable, "-B", "-c", textwrap.dedent(source), str(self.root)],
            cwd=runtime.ROOT,
            check=False,
            capture_output=True,
            text=True,
            timeout=20,
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        return result

    def test_rf_entry_ignores_timestamp_valid_stale_sdk_bytecode(self):
        with zipfile.ZipFile(self.wheel) as archive:
            archive.extractall(self.root / "site")
        self._python("""
            import importlib.util, os, py_compile, sys
            from pathlib import Path
            from tools.rf import check_profiles, evidence
            from tools.rf.__main__ import main
            assert "nrfix" not in sys.modules
            site = Path(sys.argv[1]) / "site"
            sys.path.insert(0, str(site))
            sys.pycache_prefix = str(site / "old-cache")
            src = site / "nrfix/__init__.py"
            original = src.read_bytes()
            stale = b"raise AssertionError('stale SDK cache')"
            src.write_bytes(stale.ljust(len(original)))
            stamp = src.stat()
            py_compile.compile(str(src), doraise=True, invalidation_mode=py_compile.PycInvalidationMode.TIMESTAMP)
            src.write_bytes(original)
            os.utime(src, ns=(stamp.st_atime_ns, stamp.st_mtime_ns))
            spec = importlib.util.spec_from_file_location("control", src)
            assert "stale SDK cache" in spec.loader.get_code("control").co_consts
            from tools import fixture_runtime as rt
            with rt.rf_runtime():
                import nrfix
                assert Path(nrfix.__file__) == src
                assert callable(nrfix.load_profile)
            assert sys.pycache_prefix == str(site / "old-cache")
            assert not Path(nrfix.__cached__).exists()
        """)

    def test_both_entry_points_diagnose_preimported_sdk(self):
        result = self._python("""
            import sys, nrfix
            from tools.rf.__main__ import main
            from tools.rf import evidence
            previous = sys.pycache_prefix
            assert main(["probe", "--surface", "rn", "--platform", "ios"]) == 2
            assert evidence.main([sys.argv[1]]) == 2
            assert sys.pycache_prefix == previous
        """)
        self.assertEqual(
            result.stderr.count("imported before RF runtime verification"), 2
        )

    def test_admission_rejects_a_changed_pin_and_restores_cache(self):
        self._python("""
            import sys
            from unittest.mock import patch
            from tools import fixture_runtime as runtime
            prior = sys.pycache_prefix
            path, version, digest = runtime.pinned_wheel()
            with runtime.rf_runtime():
                assert sys.pycache_prefix != prior
                with patch.object(runtime, "pinned_wheel", return_value=(path, version, "0" * 64)):
                    try:
                        runtime.runtime_identity()
                    except ValueError as error:
                        assert "pin changed" in str(error)
                    else:
                        raise AssertionError("the replacement pin was accepted")
            assert sys.pycache_prefix == prior
        """)

    def test_same_version_runtime_drift_is_rejected(self):
        site = self.root / "site"
        with zipfile.ZipFile(self.wheel) as archive:
            archive.extractall(site)
        spec = SimpleNamespace(origin=site / "nrfix/__init__.py")
        with patch.object(runtime, "find_spec", return_value=spec):
            self.assertEqual(
                runtime.runtime_identity(self.repo),
                {
                    "version": self.version,
                    "sha256": hashlib.sha256(self.wheel.read_bytes()).hexdigest(),
                },
            )
            extra = site / "nrfix/legacy.py"
            extra.touch()
            with self.assertRaisesRegex(ValueError, "files differ"):
                runtime.runtime_identity(self.repo)
            extra.unlink()
            (site / "nrfix/__init__.py").write_text("# stale runtime\n", "utf-8")
            with self.assertRaisesRegex(ValueError, "__init__.py differs"):
                runtime.runtime_identity(self.repo)
