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
