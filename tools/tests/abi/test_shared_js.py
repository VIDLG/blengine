"""Check the generated TypeScript files shipped with the two JS facades."""

import tempfile
import unittest
from pathlib import Path

from tools.abi import shared_js


class SharedJsTests(unittest.TestCase):
    def test_checked_in_projections_are_current(self) -> None:
        shared_js.sync(shared_js.ROOT, check=True)

    def test_core_drift_is_reported_without_writing_either_facade(self) -> None:
        root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        helper = root / "tools/abi/shared-js.ts"
        core = root / "crates/bleng-core/ts/index.ts"
        rn = root / "integrations/react-native-bleng/src/shared-js.ts"
        guest = root / "integrations/tauri-plugin-bleng/guest-js"
        local = guest / "core-types.ts"
        for path in (helper, core, rn, local):
            path.parent.mkdir(parents=True, exist_ok=True)
        helper.write_bytes(b"export const limit = 10;\n")
        core.write_bytes(b"export type State = 'idle';\n")

        with self.assertRaisesRegex(SystemExit, "core-types.ts"):
            shared_js.sync(root, check=True)
        self.assertFalse(local.exists())
        shared_js.sync(root, check=False)
        original = local.read_bytes()
        self.assertTrue(original.endswith(core.read_bytes()))
        self.assertTrue(rn.read_bytes().endswith(helper.read_bytes()))
        self.assertEqual(rn.read_bytes(), (guest / "shared-js.ts").read_bytes())

        core.write_bytes(b"export type State = 'idle' | 'active';\n")
        with self.assertRaisesRegex(SystemExit, "core-types.ts"):
            shared_js.sync(root, check=True)
        self.assertEqual(local.read_bytes(), original)
        shared_js.sync(root, check=False)
        shared_js.sync(root, check=True)
        self.assertTrue(local.read_bytes().endswith(core.read_bytes()))
        self.assertEqual(rn.read_bytes(), (guest / "shared-js.ts").read_bytes())

    def test_bleng_types_and_reason_projections_sync_cleanly(self) -> None:
        root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        helper = root / "tools/abi/shared-js.ts"
        core = root / "crates/bleng-core/ts/index.ts"
        rn_types = root / "integrations/react-native-bleng/src/types"
        rn_reason = root / "integrations/react-native-bleng/src/reason.ts"
        guest = root / "integrations/tauri-plugin-bleng/guest-js"
        for path in (helper, core, rn_reason):
            path.parent.mkdir(parents=True, exist_ok=True)
        rn_types.mkdir(parents=True, exist_ok=True)
        guest.mkdir(parents=True, exist_ok=True)
        helper.write_text("export const limit = 10;\n", encoding="utf-8")
        core.write_text("export type State = 'idle';\n", encoding="utf-8")
        (rn_types / "BlengFailure.ts").write_text(
            "export interface BlengFailureInfo { code: string }\n",
            encoding="utf-8",
        )
        (rn_types / "BlengCentral.ts").write_text(
            "import type { BlengFailureInfo } from './BlengFailure'\n\nexport interface BlengCentral { fail?: BlengFailureInfo }\n",
            encoding="utf-8",
        )
        rn_reason.write_text(
            "import type { BlengFailureInfo } from './types/BlengFailure'\nexport const failureReason = (f: BlengFailureInfo) => f.code\n",
            encoding="utf-8",
        )

        with self.assertRaisesRegex(SystemExit, "bleng-types.ts"):
            shared_js.sync(root, check=True)
        shared_js.sync(root, check=False)
        shared_js.sync(root, check=True)

        projected_types = (guest / "bleng-types.ts").read_text(encoding="utf-8")
        self.assertNotIn("from './BlengFailure'", projected_types)
        self.assertIn("export interface BlengFailureInfo", projected_types)
        self.assertIn("export interface BlengCentral", projected_types)
        projected_reason = (guest / "reason.ts").read_text(encoding="utf-8")
        self.assertIn("from './bleng-types'", projected_reason)
