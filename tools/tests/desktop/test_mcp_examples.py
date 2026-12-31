"""Check MCP consumer permissions without starting a client, model or radio."""

import json
import unittest
from pathlib import Path

import yaml

EXAMPLES = Path(__file__).resolve().parents[3] / "examples" / "mcp"
SERVICE = ["--allow-service", "REPLACE_WITH_APPROVED_SERVICE_UUID"]
PROFILES = {
    "scan": ["mcp", "--backend", "apple", "--allow-scan"],
    "apple": ["mcp", "--backend", "apple", *SERVICE],
    "daemon": ["mcp", "--daemon-socket", "REPLACE_WITH_ABSOLUTE_SOCKET_PATH", *SERVICE],
    "fake": ["mcp", "--backend", "fake"],
}
SCAN_TOOLS = {"ble_info", "ble_status", "ble_scan", "ble_list_devices", "ble_close"}
GATT_TOOLS = SCAN_TOOLS | {
    "ble_connect",
    "ble_wait",
    "ble_cancel",
    "ble_discover",
    "ble_get_gatt",
    "ble_read",
    "ble_read_descriptor",
    "ble_read_rssi",
    "ble_link_info",
    "ble_disconnect",
}


class McpExamplesTests(unittest.TestCase):
    def test_both_clients_cover_the_same_profiles(self):
        for directory, suffix in (
            ("deepseek-harness", ".cordis.yml"),
            ("zed", ".settings.json"),
        ):
            with self.subTest(client=directory):
                files = (EXAMPLES / directory).glob(f"*{suffix}")
                self.assertEqual(
                    {p.name.removesuffix(suffix) for p in files}, set(PROFILES)
                )

    def test_client_profiles_select_one_source_and_only_the_intended_tools(self):
        for name, args in PROFILES.items():
            with self.subTest(profile=name):
                patch = EXAMPLES / "deepseek-harness" / f"{name}.cordis.yml"
                (overlay,) = yaml.safe_load(patch.read_text("utf-8"))
                (plugin,) = overlay["insert"]
                self.assertEqual(plugin["id"], "mcp-blengine")
                self.assertEqual(plugin["name"], "@deepseek-ai/dsh-mcp-client")
                config = plugin["config"]
                self.assertEqual(config["serverName"], "blengine")
                self.assertEqual(config["transport"], "stdio")
                self.assertIs(config["failOnStartupError"], True)
                self.assertIs(config["reconnect"]["enabled"], False)
                self.assertEqual(config["command"], "bleng-desktop")
                self.assertEqual(config["args"], args)

                path = EXAMPLES / "zed" / f"{name}.settings.json"
                zed = json.loads(path.read_text("utf-8"))
                server = {key: config[key] for key in ("command", "args")}
                self.assertEqual(zed["context_servers"], {"blengine": server})
                profile = zed["agent"]["profiles"]["blengine"]
                self.assertIs(profile["enable_all_context_servers"], False)
                self.assertEqual(profile["tools"], {})
                allowed = SCAN_TOOLS if name == "scan" else GATT_TOOLS
                self.assertEqual(
                    profile["context_servers"],
                    {"blengine": {"tools": dict.fromkeys(allowed, True)}},
                )
