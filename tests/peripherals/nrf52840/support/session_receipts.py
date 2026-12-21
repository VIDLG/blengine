"""Synthetic immutable fixture inputs and receipts; no physical attestation."""

from __future__ import annotations

import json
import os
from datetime import UTC, datetime
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

from nrfix.fixture import session as fixture_session
from nrfix.resources import image_path

from tools.io.document import write_document

ROOT = Path(__file__).resolve().parents[4]


def write_v2_inputs(root: Path, variant: str = "a") -> tuple[Path, Path]:
    """Synthetic test-only digest; never export or authorize a physical image."""
    source = ROOT / "tests/peripherals/nrf52840/firmware"
    contract = json.loads(image_path(f"multifunction-rf-v2-{variant}").read_bytes())
    contract.pop("settings")
    profile = json.loads(
        (source / f"profiles/multifunction-rf-v2-{variant}.json").read_bytes()
    )
    contract.update(
        image_sha256="ab" * 32,
        service_uuid=profile["services"][0]["uuid"],
        local_name=profile["advertising"]["local_name"],
    )
    paths = root / "contract.json", root / "profile.json"
    for path, document in zip(paths, (contract, profile), strict=True):
        path.write_text(json.dumps(document), encoding="utf-8")
    return paths


def fake_attempt(root: Path) -> SimpleNamespace:
    """Create synthetic immutable inputs/receipt, explicitly not physical proof."""
    contract_path, profile_path = write_v2_inputs(root)
    contract = json.loads(contract_path.read_bytes())
    coordination = root / "coordination"
    coordination.mkdir()
    with patch.object(
        fixture_session, "identity_for_port", return_value="jlink:123456"
    ):
        plan = fixture_session.prepare_session(
            contract_path,
            profile_path,
            coordination / "fixture-session",
            port="/dev/fake-only",
            service_uuid=contract["service_uuid"],
        )
    installed = dict(contract)
    installed.pop("fixture_role")
    write_document(
        plan.receipt_path,
        {
            "schema_version": fixture_session.RECEIPT_SCHEMA_VERSION,
            "session_id": plan.session_id,
            "proof_method": fixture_session.PROOF_METHOD,
            "fixture_pid": os.getpid(),
            "fixture_pgid": os.getpgid(0),
            "port": plan.port,
            "resource_identity": plan.resource_identity,
            "contract_sha256": plan.contract_sha256,
            "profile_sha256": plan.profile_sha256,
            "advertising_policy": plan.advertising_policy,
            "captured_at_utc": datetime.now(UTC).isoformat(),
            "installed_identity": installed,
        },
    )
    return SimpleNamespace(plan=plan)
