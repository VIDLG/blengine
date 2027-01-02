"""Guards the artifact-only consumer against a version bump it did not follow.

`tests/consumers/packaged/package.json` names each tarball by a literal
`file:../../../dist/<name>/<version>/blengine-<unscoped>-<version>.tgz` path, because a consumer delta is
more readable than a generated project. The cost is that a version bump has to be written in two
places. This check compares the consumer's paths with the *source* `package.json` versions (no
`dist/` needed) and fails when they disagree, so the lane cannot point at a tarball that a pack
would never produce.

Run with `just package::test`.
"""

from __future__ import annotations

import json
import re
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from tools.packaging import dist, release_smoke
from tools.tests.support.packaging import write_tarball

PROJECT_ROOT = Path(__file__).resolve().parents[3]
CONSUMER = PROJECT_ROOT / "tests" / "consumers" / "packaged"

# The packed package -> the directory whose `package.json` declares its name and version.
SOURCES = {
    "@blengine/react-native": "integrations/react-native-bleng",
    "@blengine/tauri": "integrations/tauri-plugin-bleng/guest-js",
}


def expected_spec(name: str, version: str) -> str:
    """The `file:` spec pnpm produces for `pnpm pack` of `name@version`.

    pnpm drops the leading `@` and joins scope and name with `-`, so
    `@blengine/tauri@0.0.0` packs as `blengine-tauri-0.0.0.tgz`.
    """
    stem = name.removeprefix("@").replace("/", "-")
    return f"file:../../../dist/{name}/{version}/{stem}-{version}.tgz"


def source_version(name: str) -> str:
    declared = json.loads(
        (PROJECT_ROOT / SOURCES[name] / "package.json").read_text("utf-8")
    )
    if declared.get("name") != name:
        raise AssertionError(
            f"{SOURCES[name]}/package.json is {declared.get('name')!r}, not {name!r}"
        )
    return declared["version"]


def consumer_dependencies() -> dict[str, str]:
    declared = json.loads((CONSUMER / "package.json").read_text("utf-8"))
    return {
        name: spec
        for name, spec in declared["dependencies"].items()
        if name.startswith("@blengine/")
    }


class ConsumerPathTests(unittest.TestCase):
    def test_both_smokes_use_exactly_the_two_direct_packages(self) -> None:
        self.assertCountEqual(release_smoke.PACKAGES, SOURCES.keys())
        self.assertEqual(set(consumer_dependencies()), set(SOURCES))

    def test_each_path_names_the_version_its_source_declares(self) -> None:
        for name, spec in consumer_dependencies().items():
            with self.subTest(package=name):
                self.assertEqual(spec, expected_spec(name, source_version(name)))

    def test_consumer_needs_no_overrides_or_workspace(self) -> None:
        package = json.loads((CONSUMER / "package.json").read_text("utf-8"))
        self.assertFalse((CONSUMER / "pnpm-workspace.yaml").exists())
        for field in ("overrides", "resolutions", "pnpm", "workspaces"):
            self.assertNotIn(field, package)
        self.assertEqual(release_smoke._blengine_dependencies(package), set(SOURCES))

    def test_facades_ship_without_internal_dependencies(self) -> None:
        for name, source in SOURCES.items():
            with self.subTest(package=name):
                package = json.loads(
                    (PROJECT_ROOT / source / "package.json").read_text("utf-8")
                )
                self.assertFalse(release_smoke._blengine_dependencies(package))

    def test_smoke_rejects_an_internal_guest_dependency_before_install(self) -> None:
        root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        for name, spec in consumer_dependencies().items():
            version = source_version(name)
            directory = root / name / version
            directory.mkdir(parents=True)
            tarball = directory / Path(spec).name
            package: dict = {"name": name, "version": version, "main": "index.ts"}
            if name == "@blengine/tauri":
                package["dependencies"] = {"@blengine/bleng-core": version}
            write_tarball(
                tarball,
                {
                    "package.json": json.dumps(package),
                    "LICENSE": "MIT\n",
                    "index.ts": "",
                },
            )
            manifest = {
                "kind": "npm",
                "name": name,
                "version": version,
                "tarball": tarball.name,
                "sha256": dist.sha256(tarball),
                "bytes": tarball.stat().st_size,
            }
            (directory / "manifest.json").write_text(json.dumps(manifest), "utf-8")

        with patch("subprocess.run") as run:
            with self.assertRaisesRegex(dist.PackageError, "@blengine/bleng-core"):
                release_smoke.smoke(root, development=True, allow_registry=True)
            run.assert_not_called()

    def test_guest_packs_both_local_projections(self) -> None:
        guest = PROJECT_ROOT / SOURCES["@blengine/tauri"]
        package = json.loads((guest / "package.json").read_text("utf-8"))
        self.assertIn("dist/", package["files"])
        self.assertEqual(package["main"], "./dist/index.js")
        self.assertEqual(package["types"], "./dist/index.d.ts")
        ts_sources = "\n".join(
            path.read_text("utf-8") for path in sorted(guest.glob("*.ts"))
        )
        for module in ("core-types", "shared-js", "bleng-types", "reason"):
            with self.subTest(module=module):
                self.assertTrue((guest / f"{module}.ts").is_file())
                self.assertIn(f'from "./{module}"', ts_sources)
        self.assertNotIn("@blengine/bleng-core", ts_sources)


class ProgramTests(unittest.TestCase):
    def test_each_program_imports_only_its_package(self) -> None:
        for name, file in (
            ("@blengine/react-native", "react-native.ts"),
            ("@blengine/tauri", "tauri.ts"),
        ):
            with self.subTest(package=name):
                program = (CONSUMER / "src" / file).read_text("utf-8")
                self.assertIn(f"from '{name}'", program)
                self.assertNotIn("../", program)

    def test_the_tauri_program_uses_public_guest_types(self) -> None:
        program = (CONSUMER / "src" / "tauri.ts").read_text("utf-8")
        for name in (
            "AdapterSnapshot",
            "DeviceRecord",
            "GattService",
            "ScanFiltersInput",
        ):
            self.assertIn(name, program)

    def test_each_package_also_has_a_runtime_proof(self) -> None:
        # Typecheck proves the tarball compiles; a test proves the installed entry actually loads
        # and keeps its behavior (the RN barrel and the guest both import native/API modules at
        # load time, so this is where a packaging defect would surface).
        for name, file in (
            ("@blengine/react-native", "react-native.test.ts"),
            ("@blengine/tauri", "tauri-central.test.ts"),
            ("@blengine/tauri/commands", "tauri.test.ts"),
        ):
            with self.subTest(package=name):
                test = (CONSUMER / "src" / file).read_text("utf-8")
                self.assertIn(f"from '{name}'", test)
                self.assertGreaterEqual(test.count("it("), 3)


class JestConfigTests(unittest.TestCase):
    def setUp(self) -> None:
        self.config = (CONSUMER / "jest.config.js").read_text("utf-8")

    def test_the_packages_are_never_aliased_to_the_checkout(self) -> None:
        # A `moduleNameMapper` entry for `@blengine/...` would resolve the source tree and turn
        # this lane into a second source consumer.
        self.assertNotIn("'^@blengine", self.config)
        self.assertNotIn("'@blengine/tauri':", self.config)

    def test_only_native_and_transport_modules_are_stubbed(self) -> None:
        for stub in (
            "'^react-native$'",
            "'^@tauri-apps/api/(core|event)$'",
        ):
            with self.subTest(stub=stub):
                self.assertIn(stub, self.config)

    def test_the_transform_allowlist_names_the_packed_scope(self) -> None:
        # The packages ship TypeScript source; without this allowlist jest fails on the first
        # `export type`. The `.pnpm` branch is what makes it work under pnpm's layout.
        self.assertIn("@blengine", self.config)
        self.assertIn(".pnpm", self.config)

    def test_the_runtime_proof_runs_under_a_plain_node_environment(self) -> None:
        self.assertIn("testEnvironment: 'node'", self.config)


class LayoutTests(unittest.TestCase):
    def test_development_smoke_uses_the_isolated_consumer(self) -> None:
        recipes = (PROJECT_ROOT / "just/package/mod.just").read_text("utf-8")
        header = '\nsmoke mode="--allow-registry": all\n'
        self.assertIn(header, recipes)
        smoke = recipes.split(header, 1)[1].split("\n\n", 1)[0]
        self.assertIn("python -m tools.packaging.release_smoke --development", smoke)
        self.assertIn("--dist {{ quote(dist_root) }}", smoke)
        self.assertIn("{{ quote(mode) }}", smoke)
        self.assertNotIn("tests/consumers/packaged", smoke)

    def test_the_consumer_has_no_source_checkout_alias(self) -> None:
        # A `paths` alias would make this lane resolve the checkout and stop being artifact-only.
        tsconfig = json.loads((CONSUMER / "tsconfig.json").read_text("utf-8"))
        self.assertNotIn("extends", tsconfig)
        self.assertNotIn("paths", tsconfig["compilerOptions"])
        self.assertNotIn("baseUrl", tsconfig["compilerOptions"])

    def test_the_lockfile_is_not_tracked(self) -> None:
        ignored = (CONSUMER / ".gitignore").read_text("utf-8")
        self.assertIn("pnpm-lock.yaml", ignored.splitlines())

    def test_the_consumer_lives_outside_the_ignored_dist_directory(self) -> None:
        # `dist/` is ignored by `**/dist/`; a consumer inside it would be invisible to review.
        self.assertNotIn("dist", CONSUMER.parts)


class MavenCoverageTests(unittest.TestCase):
    """The Android coordinates the RN module compiles against must be a package we can build.

    `dist/` holds them as a local Maven repository (`kind: maven`). This guards the two halves
    against drift: the Gradle file is what an integrator's build reads, the staged repositories are
    what the packer merges. Parsing runs offline; discovery only when staging exists.
    """

    GRADLE = (
        PROJECT_ROOT
        / "integrations"
        / "react-native-bleng"
        / "android"
        / "build.gradle"
    )
    JUST = PROJECT_ROOT / "just" / "package" / "mod.just"
    STAGED = (PROJECT_ROOT / ".work" / "staged" / "android-bleng-maven",)
    DECLARED = re.compile(
        r"(?:api|implementation)\s*\(?\s*['\"]([\w.\-]+):([\w.\-]+):([\w.${}\-]+)['\"]"
    )
    # Coordinates in *our* group are shipped in the local repository package; everything else
    # (coroutines, junit, androidx, react-android) comes from a public repository, and asserting
    # those would only pin someone else's release schedule.
    PACKAGED_GROUP_PREFIX = "dev.blengine"

    def declared(self) -> dict[str, str]:
        text = self.GRADLE.read_text(encoding="utf-8")
        found: dict[str, str] = {}
        for group, artifact, version in self.DECLARED.findall(text):
            if not group.startswith(self.PACKAGED_GROUP_PREFIX):
                continue
            found[f"{group}:{artifact}"] = version
        return found

    def test_the_rn_module_declares_maven_coordinates(self) -> None:
        self.assertTrue(
            self.declared(),
            f"no `api`/`implementation` `group:artifact:version` in the {self.PACKAGED_GROUP_PREFIX} group found",
        )

    def test_the_package_recipe_merges_the_staged_repository(self) -> None:
        just = self.JUST.read_text(encoding="utf-8")
        self.assertIn(".work/staged/android-bleng-maven", just)
        # One repository for the whole Android package line: the Kotlin backend's own staged
        # repository was retired with it, and a second repo here would ship an artifact no
        # consumer depends on.
        self.assertNotIn(".work/staged/android-maven", just)

    def test_every_declared_coordinate_is_in_the_staged_repositories(self) -> None:
        if not all(repo.is_dir() for repo in self.STAGED):
            self.skipTest(
                "Android staging is absent; run the staging recipes to check coverage"
            )
        from tools.packaging import dist as package_dist

        available = {
            coordinate.label
            for repo in self.STAGED
            for coordinate in package_dist.discover_coordinates(repo)
        }
        for label, version in self.declared().items():
            with self.subTest(coordinate=label):
                if "$" in version:
                    # A Gradle property (the package version) is resolved at build time; the
                    # staged repository is what the packer actually ships.
                    self.assertTrue(
                        any(item.startswith(f"{label}:") for item in available),
                        f"{label} is not in the staged repositories: {sorted(available)}",
                    )
                else:
                    self.assertIn(f"{label}:{version}", available)


if __name__ == "__main__":
    unittest.main()
