"""Drive one managed scene in-process, on either platform, from the same phases.

This is the native implementation of `SceneDriver` (see `bleng_scan_runner`). It owns exactly
one thing: running host-owned plans against the App the host already installed, launched and
pinned, and turning the drivers' receipts into the scene's observation trace.

`spec` and `plans` describe the phases; `peer_hold` coordinates deferred faults. The
`observations` modules derive the trace from read-only phase results, without access to the
executor or fixture. A platform subclasses `NativeSceneDriver` to supply its artifact,
App binding, execution and record identity.

**A scene is a sequence of plans, not one plan.** That is a fact about the firmware, not a
style choice: a notification can only be delivered after the peer's CCC is enabled, so the
host has to act between the App's subscribe and its pull. In this lane the host does not own
the UI loop, so the boundary is a phase boundary: run the subscribe plan, let the host emit,
run the collect plan. Each phase is one run of the platform's driver against the same pinned
process (attach mode is what makes that safe — the App is never relaunched), and the trace is
derived across the phases.

A scene needs a phase list, a plan and a trace derivation.

Driver record (`driver/record.json`) states what actually ran: the artifact, the phases, the
per-phase receipts and timings. That replaces the Appium session record for this lane, and the
bundle verifier reads it by kind.
"""

from __future__ import annotations

import builtins
import json
import math
import re
import tempfile
import time
from collections.abc import Callable, Sequence
from pathlib import Path
from traceback import format_exception_only
from typing import Any

from tests.peripherals.nrf52840.nrfix_controller import NrfixGattController
from tools.io.capture import publish_new_json
from tools.io.digest import sha256_file
from tools.rf.evidence import device_digest
from tools.rf.ledgers import (  # noqa: F401 - re-exported for existing callers/tests
    _CANCELLATION_TAIL,
    _CANCELLATION_TAIL_SWAPPED,
    _RECOVERY_CYCLE_LEDGER,
    _RECOVERY_LAST_CYCLE_LEDGER,
    AUTO_CONNECT_LEDGER,
    BACKGROUND_LEDGER,
    CANCEL_CONNECT_LEDGERS,
    CANCELLATION_LEDGER_PREFIX,
    CANCELLATION_LEDGER_TAILS,
    CANCELLATION_READ_ACTIONS,
    CONNECT_FAILURE_LEDGER,
    DESCRIPTOR_IO_LEDGER,
    DISCONNECT_LEDGER,
    INVENTORY_ADOPT_LEDGER,
    IO_LEDGER,
    LINK_FACTS_LEDGER,
    SCAN_LEDGER,
    SUBSCRIPTION_LEDGER,
    UNSUPPORTED_CODE,
    WRITE_REJECT_LEDGER,
    is_not_supported,
)
from tools.rf.observations import capabilities, connections, faults, gatt, subscriptions
from tools.rf.observations.facts import SceneReadings
from tools.rf.peer_hold import (  # noqa: F401 - re-exported for existing callers/tests
    _ccc_request,
    _NativePeerHold,
    _peer_hold_spec,
    _remaining,
    fault_decision,
)
from tools.rf.plans import plans, require_descriptor_target
from tools.rf.receipt import MergedPlan, merge_phases, require_plan_receipt
from tools.rf.spec import (
    FAULT_KINDS,
    FAULT_SPECS,
    GATT_TARGET_KEYS,
    PHASES,
    PLANNED_SCENES,
    REJECT_ATT_RESULT,  # noqa: F401 - re-exported for existing callers/tests
    REPEATING_SCENES,
    SUBSCRIPTION_KINDS,
    Phase,
    SceneEvidence,
    phases_for,
)

_UNSAFE = re.compile(r"[^a-z0-9]+")


def _slug(value: str) -> str:
    return _UNSAFE.sub("-", value.casefold()).strip("-")[:48] or "attachment"


class NativeSceneDriver:
    """One in-process driver phase at a time; nothing resident, nothing to retire.

    A subclass states the three facts this module cannot know: `kind`/`record_scope` (what the
    driver record calls itself), `_artifact()` (the exact bytes that ran, and its hash), and
    `_run_phase` (how one plan becomes one receipt). Everything else — validation, phase
    sequencing, host actions and the observation derivations — is shared.
    """

    # The evidence vocabulary's driver-kind token and the record's own scope.
    kind: str = ""
    record_scope: str = ""
    # Concrete mobile platform (`"ios"` or `"android"`) when known; enables strict
    # platform-specific capability expectations (e.g. Android must execute MTU/priority/refresh
    # and bonded/companion queries; iOS must refuse them with `not_supported`).
    platform_name: str | None = None
    # Some platforms start a fresh App process per run (an instrumented test runs inside the
    # App's own process). Their scene is therefore one process with in-band host actions;
    # a platform that attaches to a resident process runs one plan per phase instead.
    one_process: bool = False

    def __init__(
        self,
        *,
        scene: SceneEvidence,
        device: str,
        app_id: str,
        output: Path,
        cwd: Path,
        fresh_install: bool = True,
        expected_local_name: str | None = None,
        service_filter: str | None = None,
        subscription: dict[str, str] | None = None,
        gatt: dict[str, str] | None = None,
        expected_service_data: tuple[str, bytes] | None = None,
        expected_manufacturer_data: tuple[int, bytes] | None = None,
    ) -> None:
        self._phases = phases_for(scene)
        if type(fresh_install) is not bool:
            raise ValueError("fresh_install must be an explicit bool")
        # Every planned scene starts by finding the declared peer, so an unnamed scan would
        # pass on any nearby radio and prove nothing about the DUT.
        if type(expected_local_name) is not str or not expected_local_name.strip():
            raise ValueError("the scene requires the fixture's expected local name")
        for name, value in (
            ("expected_local_name", expected_local_name),
            ("service_filter", service_filter),
        ):
            if value is not None and (type(value) is not str or not value.strip()):
                raise ValueError(f"{name} must be a non-empty string or absent")
        if expected_service_data is not None:
            uuid, payload = expected_service_data
            if type(uuid) is not str or not uuid:
                raise ValueError("expected_service_data needs a uuid string")
            if type(payload) is not bytes:
                raise ValueError("expected_service_data payload must be bytes")
        self._expected_service_data = expected_service_data
        if expected_manufacturer_data is not None:
            company_id, mfg_payload = expected_manufacturer_data
            if type(company_id) is not int or not (0 <= company_id <= 0xFFFF):
                raise ValueError("expected_manufacturer_data needs a uint16 company_id")
            if type(mfg_payload) is not bytes:
                raise ValueError("expected_manufacturer_data payload must be bytes")
        self._expected_manufacturer_data = expected_manufacturer_data
        subscription_scene = scene.kind in SUBSCRIPTION_KINDS
        if subscription_scene:
            if type(subscription) is not dict or set(subscription) != {
                "uuid",
                "mode",
                "value",
            }:
                raise ValueError(
                    "a subscription scene needs the profile-derived uuid/mode/value"
                )
            if subscription["mode"] not in ("notification", "indication"):
                raise ValueError("unsupported subscription mode")
        elif subscription is not None:
            raise ValueError("this scene declares no subscription")
        required_gatt = GATT_TARGET_KEYS.get(scene.kind)
        if required_gatt is not None:
            if type(gatt) is not dict or set(gatt) != required_gatt:
                raise ValueError(
                    f"the {scene.kind} scene needs the profile-derived "
                    f"{sorted(required_gatt)} target"
                )
            if type(gatt["uuid"]) is not str or not gatt["uuid"].strip():
                raise ValueError("the GATT target needs a characteristic UUID")
            if scene.kind == "descriptor-io":
                assert subscription is not None
                require_descriptor_target(gatt, subscription)
            if "write" in required_gatt:
                text = gatt["write"]
                max_len = 244 if scene.kind == "link-facts" else 16
                # The App's write input encodes UTF-8 text, so a payload that is not printable
                # ASCII could not be declared through this surface; refuse rather than write
                # something else.
                if (
                    type(text) is not str
                    or not text
                    or len(text) > max_len
                    or text.strip() != text
                    or not text.isprintable()
                    or not text.isascii()
                ):
                    raise ValueError(
                        f"the io write payload must be 1..{max_len} printable ASCII bytes"
                    )
            if "write_no_response" in required_gatt:
                nr_text = gatt["write_no_response"]
                if (
                    type(nr_text) is not str
                    or not nr_text
                    or len(nr_text) > 16
                    or nr_text.strip() != nr_text
                    or not nr_text.isprintable()
                    or not nr_text.isascii()
                ):
                    raise ValueError(
                        "the io write_no_response payload must be 1..16 printable ASCII bytes"
                    )
                if "write" in required_gatt and nr_text == gatt["write"]:
                    raise ValueError(
                        "the io write_no_response payload must differ from write"
                    )
        elif gatt is not None:
            raise ValueError("this scene declares no read/write target")
        self._scene = scene
        self._device = device
        self._app_id = app_id
        self._output = output.absolute()
        self._cwd = cwd.absolute()
        self._fresh_install = fresh_install
        self._expected_local_name = expected_local_name
        self._service_filter = service_filter
        self._subscription = subscription
        self._gatt = gatt
        self._hold: _NativePeerHold | None = None
        self._advertising_withdrawn = False
        self._host_actions: list[dict[str, Any]] = []
        self._completed_handoffs: list[str] = []
        self._handoff_deadline: float | None = None
        self._run_id: str | None = None
        self._driven = False
        self._merged_plan: MergedPlan | None = None
        # The one run a one-process scene performed, unsliced: the run itself is what a
        # reviewer reads first, and every phase view is a derivation of it.
        self._run_document: dict[str, Any] | None = None

    # -- platform seams -------------------------------------------------------

    def _artifact(self) -> dict[str, Any]:
        """The exact artifact this lane runs, by kind and hash, for handoff and record."""
        raise NotImplementedError

    def _require_artifact(self) -> None:
        """Re-prove locally that the artifact has not changed (arms the driver)."""
        raise NotImplementedError

    def _require_platform(self, *, platform: str, candidate: Any, phone: Any) -> None:
        """Refuse a platform, candidate owner or phone lease this lane cannot drive."""
        raise NotImplementedError

    def _bind_candidate(
        self, candidate: Any, *, require_owner: Callable[[], None], deadline: float
    ) -> Callable[[], None]:
        """Take the App this run installed and launched, without a remote driver."""
        raise NotImplementedError

    def _run_phase(
        self, phase: Phase, raw: Path, options: dict[str, Any], *, timeout: float
    ) -> dict[str, Any]:
        """Run one plan and return the driver's published result."""
        raise NotImplementedError

    def _run_scene_plan(
        self,
        raw: Path,
        options: dict[str, Any],
        *,
        timeout: float,
        on_handoff: Callable[[str], None],
    ) -> dict[str, Any]:
        """Run the whole scene as one plan, pausing for each host action in band."""
        raise NotImplementedError

    def _phase_extra(self, result: dict[str, Any]) -> dict[str, Any]:
        """Per-phase record fields this lane's executor can state; nothing by default."""
        return {}

    def _publish_diagnostics(
        self, raw: Path, phase: Phase, result: dict[str, Any]
    ) -> None:
        """Copy a phase's bounded textual diagnostics beside the receipts."""

    # -- identity -------------------------------------------------------------

    def _plans(self) -> dict[str, tuple[dict[str, Any], ...]]:
        return plans(
            fresh_install=self._fresh_install,
            attach=True,
            expected_local_name=self._expected_local_name,
            service_filter=self._service_filter,
            subscription=self._subscription,
            gatt=self._gatt,
            scene=self._scene.name,
            cycles=self._scene.cycles,
        )

    def _steps(self, phase: Phase) -> tuple[dict[str, Any], ...]:
        plans = self._plans()
        name = self._plan_name(phase)
        if name not in plans:
            raise RuntimeError(f"the driver lane has no plan {name!r}")
        return plans[name]

    @property
    def session(self) -> str:
        if self._run_id is None:
            raise RuntimeError("the native driver has no scene run yet")
        return f"{self.kind}:{self._run_id}"

    def require_handoff(
        self,
        *,
        platform: str,
        candidate: Any,
        phone: Any,
        run_id: str,
        app_id: str,
        deadline: float,
    ) -> dict[str, Any]:
        self._require_platform(platform=platform, candidate=candidate, phone=phone)
        if app_id != self._app_id or phone.device != self._device:
            raise RuntimeError("native driver device/App identity differs from the run")
        _remaining(deadline)
        if self._driven or self._run_id is not None:
            raise RuntimeError("the native driver is one-shot per scene")
        self._handoff_deadline = deadline
        self._run_id = run_id
        return self._handoff_document()

    def _handoff_document(self) -> dict[str, Any]:
        return {
            "kind": self.kind,
            "session_id": self.session,
            **self._artifact(),
            "plan": self._scene.name,
            "phases": [phase.name for phase in self._phases],
            "steps": sum(len(self._steps(phase)) for phase in self._phases),
            "fresh_install": self._fresh_install,
            "subscription": None
            if self._subscription is None
            else {
                "uuid": self._subscription["uuid"],
                "mode": self._subscription["mode"],
            },
            "gatt": None
            if self._gatt is None
            else {
                "uuid": self._gatt["uuid"],
                "write_bytes": len(self._gatt["write"])
                if "write" in self._gatt
                else None,
                **(
                    {"write_no_response_bytes": len(self._gatt["write_no_response"])}
                    if "write_no_response" in self._gatt
                    else {}
                ),
            },
        }

    def arm(self, deadline: float) -> None:
        """Re-verify locally: the pinned artifact is unchanged and time remains.

        There is no remote session to re-prove and no HTTP budget to narrow. The App's own
        identity is the candidate's checkpoint at the scene boundaries.
        """
        self._require_artifact()
        _remaining(deadline)

    # -- ownership ------------------------------------------------------------

    def bind(
        self,
        candidate: Any,
        *,
        require_owner: Callable[[], None],
        deadline: float,
    ) -> Callable[[], None]:
        return self._bind_candidate(
            candidate, require_owner=require_owner, deadline=deadline
        )

    def click_identity(self) -> Callable[[], None] | None:
        # An in-process target owns the taps it makes, so it cannot re-prove the process
        # between them. The identity checkpoint brackets the scene instead.
        return None

    # -- scene ----------------------------------------------------------------

    def _plan_document(self) -> dict[str, Any]:
        return {
            "schema_version": 1,
            "scene": self._scene.name,
            "attach": True,
            "fresh_install": self._fresh_install,
            "phases": [
                {
                    "name": phase.name,
                    "host": phase.host,
                    "steps": list(self._steps(phase)),
                }
                for phase in self._phases
            ],
        }

    def drive(self, scene: SceneEvidence, options: dict[str, Any]) -> None:
        if scene is not self._scene:
            raise RuntimeError("native driver scene differs from the prepared scene")
        if self._driven:
            raise RuntimeError("the native driver is one-shot per scene")
        self._driven = True
        self._output.mkdir(mode=0o700, parents=True, exist_ok=False)
        timeout = options["timeout"]
        if (
            type(timeout) not in (int, float)
            or not math.isfinite(timeout)
            or timeout <= 0
        ):
            raise ValueError("the scene needs a finite positive budget")
        deadline = options.get("deadline")
        _remaining(deadline)
        # Pin both limits once. Plan publication, phases and handoffs spend the
        # same budget, even if the platform holds on to its copy of the options.
        deadline = min(deadline, time.monotonic() + timeout)
        if self._handoff_deadline is not None:
            deadline = min(deadline, self._handoff_deadline)
        options = {**options, "deadline": deadline}
        self._last_lease_renew = (
            getattr(options.get("fixture"), "_started_at", None) or time.monotonic()
        )
        expected = [phase.host for phase in self._phases if phase.host is not None]
        completed = self._completed_handoffs
        handoff_error: BaseException | None = None

        def handoff(action: str) -> None:
            nonlocal handoff_error
            if handoff_error is not None:
                raise handoff_error
            try:
                index = len(completed)
                if index >= len(expected) or action != expected[index]:
                    raise RuntimeError(
                        f"unexpected host handoff {action!r} after {completed!r}, "
                        f"expected {expected!r}"
                    )
                self._host_action(action, options)
            except BaseException as error:
                # A failed or uncertain mutation cannot be retried by the IPC loop.
                handoff_error = error
                raise
            completed.append(action)

        publish_new_json(self._output / "plan.json", self._plan_document())
        # The raw runs (xcresult, xcodebuild log, staged xctestrun) are tool storage, not
        # evidence: they stay outside the bundle so a replay reads the derived witnesses
        # below rather than a multi-gigabyte result bundle.
        per_phase: dict[str, dict[str, Any]] = {}
        failure: BaseException | None = None
        observations: list[str] = []
        with tempfile.TemporaryDirectory(prefix="bleng-scene-") as temporary:
            raw = Path(temporary)
            try:
                if self.one_process:
                    # The whole scene is one process, with the host's actions announced and
                    # confirmed inside it. The single receipt is then sliced back into the
                    # phase views the trace derivations already expect, so a scene's meaning
                    # is identical on both platforms.
                    try:
                        remaining = _remaining(deadline)
                        merged = self._run_scene_plan(
                            raw,
                            {**options, "timeout": remaining},
                            timeout=remaining,
                            on_handoff=handoff,
                        )
                        self._run_document = merged
                        if handoff_error is not None:
                            raise handoff_error
                        merged_verdict = (
                            (merged.get("receipt") or {}).get("verdict")
                            if isinstance(merged.get("receipt"), dict)
                            else None
                        )
                        if (
                            merged.get("status") == "passed"
                            and merged_verdict == "passed"
                        ):
                            require_plan_receipt(
                                merged["receipt"],
                                driver=self._artifact()["driver"],
                                run_id=self._run_id,
                                scene=scene.name,
                                steps=self._merged_steps(),
                            )
                        per_phase = self._split_phases(merged)
                        if merged.get("status") != "passed" or (
                            merged_verdict is not None and merged_verdict != "passed"
                        ):
                            detail = (
                                merged.get("failure")
                                or (merged.get("receipt") or {}).get("failure")
                                or f"status={merged.get('status')!r} verdict={merged_verdict!r}"
                            )
                            raise RuntimeError(
                                f"the in-process scene runner did not pass: {detail}"
                            )
                    except BaseException:
                        # The executor publishes its own result even when it fails, and that
                        # is what explains the failure in the bundle. Slicing can fail too,
                        # and the whole receipt is still the only thing that says why.
                        try:
                            retained = self._retained(
                                raw / self._scene.name / str(self._run_id)
                            )
                        except (OSError, ValueError, RuntimeError):
                            retained = None
                        keep = self._run_document or retained
                        if keep is not None:
                            self._run_document = keep
                            per_phase.setdefault(self._phases[0].name, keep)
                        raise
                else:
                    for phase in self._phases:
                        if phase.host is not None:
                            handoff(phase.host)
                        try:
                            remaining = _remaining(deadline)
                            per_phase[phase.name] = self._run_phase(
                                phase,
                                raw,
                                {**options, "timeout": remaining},
                                timeout=remaining,
                            )
                        except BaseException:
                            # The lane publishes its own result even when the phase fails, and
                            # that result is what explains the failure in the bundle. Keeping
                            # it is best effort: a phase that never started has none, and the
                            # original failure must survive either way.
                            try:
                                per_phase[phase.name] = self._retained(
                                    raw / phase.name / str(self._run_id)
                                )
                            except (OSError, ValueError, RuntimeError):
                                pass
                            raise
                _remaining(deadline)
                if completed != expected:
                    raise RuntimeError(
                        f"incomplete host handoffs: completed {completed!r}, expected {expected!r}"
                    )
                if scene.kind in FAULT_KINDS:
                    if self._hold is None:
                        raise RuntimeError("missing peer hold receipt")
                    operation, _, decision = FAULT_SPECS[scene.kind]
                    self._hold.require_receipt(operation, decision)
                observations = self._observations(per_phase)
            except BaseException as error:  # noqa: BLE001 -- publish, then re-raise
                failure = error
            if failure is None:
                self._publish(raw, scene, per_phase, None)
            else:
                try:
                    self._publish(raw, scene, per_phase, failure)
                except Exception as publish_error:  # noqa: BLE001 -- retain primary failure
                    failure.add_note(
                        f"driver witness publication failed: {publish_error}"
                    )
                except BaseException as publish_abort:  # noqa: BLE001 -- preserve both interrupts
                    raise builtins.BaseExceptionGroup(
                        "driver witness publication interrupted while handling primary failure",
                        [failure, publish_abort],
                    ) from failure
        if failure is not None:
            raise failure
        for observation in observations:
            options["observations"].append(observation)

    def _plan_name(self, phase: Phase) -> str:
        """The plan's identity: the scene alone when it has one phase, else scene.phase."""
        return (
            self._scene.name
            if len(self._phases) == 1
            else (f"{self._scene.name}.{phase.name}")
        )

    def _merged_steps(self) -> tuple[dict[str, Any], ...]:
        self._merged_plan = merge_phases(
            self._phases, self._steps, one_process=self.one_process
        )
        return self._merged_plan.steps

    @staticmethod
    def _attach_plan_steps(
        result: dict[str, Any], steps: Sequence[dict[str, Any]]
    ) -> dict[str, Any]:
        """Re-attach the plan step to each row of a flat executor receipt.

        A one-process executor (Android) returns rows that are sliced back into phase views by
        `_split_phases`, which attaches the plan step. A per-phase executor (the iOS XCTest
        lane) runs one plan per phase and publishes the same flat row shape, but there is no
        merge to slice; without this the derivations cannot read the plan's `id`, `enabled`,
        `for` or `waitAny` fields, and the scan's `tapUntil` row looks absent.

        A row that already carries `step` (the older iOS receipt shape) is left unchanged, so
        both executor generations decode against the same vocabulary.
        """
        receipt = result.get("receipt")
        if type(receipt) is not dict:
            return result
        rows = receipt.get("steps")
        if type(rows) is not list:
            return result
        for row, step in zip(rows, steps):
            if type(row) is dict and "step" not in row:
                row["step"] = step
        return result

    def _split_phases(self, merged: dict[str, Any]) -> dict[str, dict[str, Any]]:
        if self._merged_plan is None:
            raise RuntimeError("the merged plan was never built for this driver")
        return self._merged_plan.split(merged)

    @staticmethod
    def _retained(run_dir: Path) -> dict[str, Any]:
        path = run_dir / "result.json"
        if not path.is_file():
            raise RuntimeError("the scene driver published no result at all")
        parsed = json.loads(path.read_text(encoding="utf-8"))
        if not isinstance(parsed, dict):
            raise ValueError(  # noqa: TRY004
                "retained scene driver result must be a JSON object"
            )
        return parsed

    def _host_action(self, action: str, options: dict[str, Any]) -> None:
        """Perform the host's own single-protocol ``nrfix gatt`` step between App phases."""
        deadline = options.get("deadline")
        _remaining(deadline)
        controller: NrfixGattController = options["fixture"]

        def require_authority() -> None:
            options["require_app_authority"]()
            _remaining(deadline)

        def maybe_renew_lease() -> None:
            # Keep long multi-cycle scenes (such as recovery-ten) alive past the DK's lease.
            spec = getattr(controller, "spec", None)
            if spec is not None and hasattr(controller, "renew_lease"):
                renew_after = max(1.0, float(spec.seconds) / 2.0)
                now = time.monotonic()
                last_renew = getattr(self, "_last_lease_renew", now)
                if now - last_renew >= renew_after:
                    require_authority()
                    controller.renew_lease(
                        int(spec.seconds), timeout=min(_remaining(deadline), 15.0)
                    )
                    self._last_lease_renew = time.monotonic()

        if action == "publish":
            if self._subscription is None:
                raise RuntimeError("this scene declares no fixture emission")
            role = self._scene.characteristic_role
            if role is None:
                raise ValueError("the scene declares no characteristic role")
            mode = (
                "indicate"
                if self._subscription.get("mode") == "indication"
                else "notify"
            )
            payload = bytes.fromhex(self._subscription["value"])
            link = {}
            if self._scene.kind in FAULT_KINDS:
                link["conn_id"] = self._peer_hold(options).require_connection()
            require_authority()
            ack = controller.publish(
                role, payload, mode=mode, timeout=_remaining(deadline), **link
            )
            require_authority()
            self._host_actions.append(
                {
                    "action": "publish",
                    "role": role,
                    "mode": mode,
                    "value_hex": payload.hex(),
                    "event": ack,
                    **link,
                }
            )
            maybe_renew_lease()
            return
        if action == "drop":
            require_authority()
            disconnected = controller.end_link(
                reason=0x13, timeout=_remaining(deadline)
            )
            require_authority()
            self._host_actions.append({"action": "drop", "event": disconnected})
            maybe_renew_lease()
            return
        if action == "withdraw":
            require_authority()
            updated = controller.update_advertising(
                self._expected_local_name or "RF-Withdrawn",
                connectable=False,
                timeout=_remaining(deadline),
            )
            self._advertising_withdrawn = True
            require_authority()
            self._host_actions.append({"action": "withdraw", "event": updated})
            maybe_renew_lease()
            return
        if action == "resume":
            require_authority()
            if self._scene.kind == "inventory-adopt":
                controller.wait_disconnected(timeout=min(_remaining(deadline), 30.0))
                require_authority()
            if self._advertising_withdrawn:
                # Passing empty name/mfg with connectable=True instructs nrfix-dk to reset any
                # AdvOverride and restore the frozen profile's ADV_IND (with 128-bit service UUID
                # and manufacturer data) + SCAN_RSP intact.
                event = controller.update_advertising(
                    "",
                    connectable=True,
                    mfg_company_id=0,
                    mfg_payload_hex="",
                    timeout=_remaining(deadline),
                )
                self._advertising_withdrawn = False
            else:
                # Advertising was never withdrawn (e.g. persistent advertising resumed automatically
                # after `drop` / `inventory-adopt` disconnect). Poll board state briefly so a
                # millisecond-scale Connected -> Advertising transition never fails spuriously.
                resume_deadline = min(_remaining(deadline), 5.0) + time.monotonic()
                event = controller.query_state(timeout=_remaining(deadline))

                def _is_idle_advertising(state: Any) -> bool:
                    return (
                        isinstance(state, dict)
                        and type(state.get("mode")) is int
                        and state["mode"] == 1
                        and type(state.get("active_connections")) is int
                        and state["active_connections"] == 0
                    )

                while (
                    not _is_idle_advertising(event)
                    and time.monotonic() < resume_deadline
                ):
                    time.sleep(0.1)
                    require_authority()
                    event = controller.query_state(timeout=_remaining(deadline))
                if not _is_idle_advertising(event):
                    raise RuntimeError(
                        "fixture did not resume idle advertising after disconnect: "
                        f"mode={event.get('mode')!r} "
                        f"active_connections={event.get('active_connections')!r}"
                    )
            require_authority()
            self._host_actions.append({"action": "resume", "event": event})
            maybe_renew_lease()
            return
        if action in {"hold-arm", "hold-verify", "hold-release", "hold-reject"}:
            hold = self._peer_hold(options)
            if action == "hold-arm":
                hold.arm()
            elif action == "hold-verify":
                hold.require_held()
            elif action == "hold-release":
                hold.resolve("commit")
            else:
                hold.require_held()
                hold.resolve("reject")
            assert hold.connected is not None
            self._host_actions.append(
                {
                    "action": action,
                    "seq": hold.seq,
                    "conn_id": hold.connected["conn_id"],
                }
            )
            maybe_renew_lease()
            return
        raise RuntimeError(f"unknown host action {action!r}")

    def _peer_hold(self, options: dict[str, Any]) -> _NativePeerHold:
        """The one deferred hold this scene may arm over ``NrfixGattController``."""
        if self._hold is None:
            role = self._scene.characteristic_role
            if role is None:
                raise ValueError("the scene declares no characteristic role")
            operation, requested, _ = _peer_hold_spec(
                self._scene.kind, self._gatt, self._subscription
            )
            target = self._subscription if operation == "ccc" else self._gatt
            assert target is not None
            self._hold = _NativePeerHold(
                controller=options["fixture"],
                role=role,
                target_uuid=target["uuid"],
                operation=operation,
                requested=requested,
                decision=fault_decision(self._scene.kind),
                guard=options["require_app_authority"],
                deadline=options["deadline"],
            )
        return self._hold

    # -- trace ----------------------------------------------------------------

    def _observations(self, per_phase: dict[str, dict[str, Any]]) -> list[str]:
        reads = SceneReadings(
            phases=per_phase,
            first_phase=self._phases[0].name,
            expected_local_name=self._expected_local_name,
            service_filter=self._service_filter,
            expected_service_data=self._expected_service_data,
            expected_manufacturer_data=self._expected_manufacturer_data,
        )
        kind = self._scene.kind
        match kind:
            case _ if kind in FAULT_KINDS:
                target = self._subscription or self._gatt
                assert target is not None
                observed = faults.derive(kind, reads, target)
            case "scan":
                observed = connections.scan(reads)
            case "auto-connect":
                observed = connections.auto_connect(reads)
            case "connect-failure":
                observed = connections.connect_failure(reads)
            case "cancel-connect":
                observed = connections.cancel_connect(reads)
            case "disconnect":
                if self._subscription is None or self._gatt is None:
                    raise RuntimeError(
                        "the disconnect scene needs its declared targets"
                    )
                observed = connections.disconnect(reads, self._gatt, self._subscription)
            case _ if kind in REPEATING_SCENES:
                assert self._gatt is not None
                observed = connections.recovery(reads, self._gatt, self._scene.cycles)
            case "io":
                assert self._gatt is not None
                observed = gatt.io(reads, self._gatt)

            case "descriptor-io":
                if self._subscription is None or self._gatt is None:
                    raise RuntimeError(
                        "the descriptor scene needs its declared targets"
                    )
                observed = gatt.descriptor_io(reads, self._gatt, self._subscription)
            case "subscription":
                assert self._subscription is not None
                observed = subscriptions.subscription(reads, self._subscription)
            case "background":
                assert self._subscription is not None
                observed = subscriptions.background(reads, self._subscription)

            case "link-facts":
                assert self._gatt is not None
                observed = capabilities.link_facts(
                    reads, self._gatt, self.platform_name
                )
            case "inventory-adopt":
                observed = capabilities.inventory_adopt(reads, self.platform_name)
            case _:
                raise RuntimeError(f"no observation derivation for a {kind!r} scene")
        if observed != list(self._scene.trace):
            raise RuntimeError(
                f"native observations do not describe the {self._scene.name} scene: "
                f"{observed}"
            )
        return observed

    # -- witnesses ------------------------------------------------------------

    def _publish(
        self,
        raw: Path,
        scene: SceneEvidence,
        per_phase: dict[str, dict[str, Any]],
        failure: BaseException | None,
    ) -> None:
        """Write the driver's witnesses; a failed scene still explains itself."""
        phases: list[dict[str, Any]] = []
        published_once: set[str] = set()
        scene_artifact: dict[str, str] | None = None
        for phase in self._phases:
            result = per_phase.get(phase.name)
            entry: dict[str, Any] = {
                "name": phase.name,
                "host": phase.host,
                "steps": len(self._steps(phase)),
                "result": None,
                "status": "failed",
                "step_seconds_total": None,
                **self._phase_extra(result or {}),
            }
            if result is not None:
                if self.one_process and self._run_document is not None:
                    # One process ran the whole scene: publish that run once, then each
                    # phase's own slice, so a reviewer sees both the run and the view a
                    # derivation consumed.
                    run_name = f"scene-{_slug(self._scene.name)}.json"
                    if run_name not in published_once:
                        run_path = self._output / run_name
                        publish_new_json(run_path, self._run_document)
                        scene_artifact = {
                            "path": run_name,
                            "sha256": sha256_file(run_path),
                        }
                        published_once.add(run_name)
                published = f"phase-{_slug(phase.name)}.json"
                receipt_name = f"receipt-{_slug(phase.name)}.json"
                published_path = self._output / published
                receipt_path = self._output / receipt_name
                if published not in published_once:
                    publish_new_json(published_path, result)
                    if isinstance(result.get("receipt"), dict):
                        publish_new_json(receipt_path, result["receipt"])
                    published_once.add(published)
                entry.update(
                    result=published,
                    result_sha256=sha256_file(published_path),
                    status=result.get("status", "failed"),
                    step_seconds_total=result.get("step_seconds_total"),
                )
                if receipt_path.is_file():
                    entry["receipt"] = receipt_name
                    entry["receipt_sha256"] = sha256_file(receipt_path)
                self._publish_diagnostics(raw, phase, result)
            phases.append(entry)
        record: dict[str, Any] = {
            "schema_version": 1,
            "scope": self.record_scope,
            "run_id": self._run_id,
            "kind": self.kind,
            "session_id": self.session,
            "device_sha256": device_digest(self._device),
            "app_id": self._app_id,
            **self._artifact(),
            "plan": scene.name,
            "phases": phases,
            "steps": sum(entry["steps"] for entry in phases),
            "status": "failed" if failure is not None else "passed",
            "primary_error": None
            if failure is None
            else "".join(format_exception_only(failure)).strip(),
        }
        if scene_artifact is not None:
            record["scene_artifact"] = scene_artifact
        if isinstance(self._run_document, dict) and "resources" in self._run_document:
            record["resources"] = self._run_document["resources"]
        if scene.kind in FAULT_KINDS:
            record["completed_handoffs"] = self._completed_handoffs
            if self._hold is not None:
                try:
                    record["peer_hold"] = self._hold.evidence()
                except (
                    Exception
                ) as error:  # Keep a failed scene's original error and App receipts.
                    if failure is None:
                        raise
                    record["peer_hold_error"] = str(error)
        publish_new_json(self._output / "record.json", record)

    # -- retirement -----------------------------------------------------------

    def require_closed(self) -> None:
        """Nothing resident: every phase returns only after its driver run has exited."""

    def close(self, deadline: float) -> None:
        """Nothing to retire; the driver runs are over before `drive` returns."""


__all__ = ["PHASES", "PLANNED_SCENES", "NativeSceneDriver", "Phase"]
