"""Keep consumer profiles on the same safe product entry point, without running a model."""

import json
import unittest
from pathlib import Path

import yaml

EXAMPLES = Path(__file__).resolve().parents[3] / "examples"


class McpExamplesTests(unittest.TestCase):
    def test_client_profiles_match_and_do_not_grant_writes_or_workspace_tools(self):
        for name in ("fake", "apple", "daemon"):
            with self.subTest(profile=name):
                patch = EXAMPLES / "deepseek-harness" / f"{name}.cordis.yml"
                (overlay,) = yaml.safe_load(patch.read_text("utf-8"))
                (plugin,) = overlay["insert"]
                self.assertEqual(plugin["name"], "@deepseek-ai/dsh-mcp-client")
                config = plugin["config"]
                self.assertEqual(config["transport"], "stdio")
                self.assertFalse(config["reconnect"]["enabled"])
                path = EXAMPLES / "zed" / f"{name}.settings.json"
                zed = json.loads(path.read_text("utf-8"))
                server = zed["context_servers"][config["serverName"]]
                self.assertEqual(config["command"], "bleng-desktop")
                self.assertEqual(server, {k: config[k] for k in ("command", "args")})
                args = config["args"]
                self.assertEqual(args[0], "mcp")
                profile = zed["agent"]["profiles"]["blengine"]
                self.assertFalse(profile["enable_all_context_servers"])
                self.assertFalse(profile["tools"])
                tools = profile["context_servers"]["blengine"]["tools"]
                self.assertNotIn("bleng_write", tools)
                if name == "fake":
                    self.assertEqual(args, ["mcp", "--backend", "fake"])
                    self.assertTrue(tools["bleng_read"])
                else:
                    self.assertEqual(
                        args[-2:],
                        ["--allow-service", "REPLACE_WITH_APPROVED_SERVICE_UUID"],
                    )
                    expected = (
                        ["--backend", "apple"]
                        if name == "apple"
                        else ["--daemon-socket", "REPLACE_WITH_ABSOLUTE_SOCKET_PATH"]
                    )
                    self.assertEqual(args[1:-2], expected)
                    self.assertEqual(
                        set(tools),
                        {"bleng_info", "bleng_status", "bleng_scan", "bleng_close"},
                    )
