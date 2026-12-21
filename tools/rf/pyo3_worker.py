"""Isolated candidate worker, passed to python -IBS -c by pyo3_apple."""

import json
import os
import select
import sys
import threading
import time


def command(timeout=15):
    # Never prefetch the next line into a buffer invisible to select or another thread.
    if not select.select([0], [], [], timeout)[0]:
        raise TimeoutError
    line = sys.stdin.buffer.raw.readline(2049)
    if len(line) > 2048 or not line.endswith(b"\n"):
        raise EOFError
    return line


def receive_event(channel, deadline):
    remaining = int((deadline - time.monotonic()) * 1000)
    if remaining <= 0:
        raise TimeoutError
    line = channel.receive(timeout_ms=remaining)
    if not line.endswith(b"\n") or line.count(b"\n") != 1 or len(line) > 2048:
        raise ValueError
    return line, json.loads(line)


def event(channel, deadline):
    line, row = receive_event(channel, deadline)
    sys.stdout.buffer.write(line)
    sys.stdout.buffer.flush()
    return row


def gatt(lease, channel, args, image):
    finished = threading.Event()

    def relay():
        end = time.monotonic() + 35
        try:
            while True:
                row = event(channel, end)
                name = row["event"]
                if name == "finished":
                    channel.close()
                    finished.set()
                    return
                if name in ("connected", "terminal", "publication") or (
                    name == "held" and "ticket_sha256" in row
                ):
                    channel.send(command(max(0, end - time.monotonic())))
                elif name not in ("armed", "held", "submitted"):
                    raise ValueError
        finally:
            if not finished.is_set():
                channel.close()

    thread = threading.Thread(target=relay, daemon=True)
    thread.start()
    try:
        cycle = lease.gatt(
            args["port"], image, channel, seconds=30, expect_snapshot=args["snapshot"]
        )
        thread.join(5)
        if thread.is_alive() or not finished.is_set():
            raise RuntimeError
        return cycle
    finally:
        if thread.is_alive():
            channel.close()
            thread.join(2)


def admission_fields(kind, status):
    # Shared by the isolated sender and the coordinator receiving its JSON.
    if type(kind) is not str or kind not in (
        "Rejected",
        "Timeout",
        "Unconfirmed",
        "NotIdle",
        "Changed",
        "Interrupted",
        "Frame",
        "Io",
        "Device",
        "LostLease",
        "Open",
        "Handshake",
        "Cleanup",
        "NoPeer",
        "Cancelled",
        "Coordination",
    ):
        return {}
    fields = {"diagnostic": kind}
    if kind == "Rejected" and type(status) is int and 1 <= status <= 255:
        fields["status"] = status
    return fields


def held_admission(sdk, pool, job, channel, deadline):
    from concurrent.futures import FIRST_COMPLETED, wait

    # One full-budget receive: timing out a series of short receives could lose
    # the Connected acknowledgement just as the SDK hands it to the consumer.
    first = pool.submit(receive_event, channel, deadline)
    done, _ = wait(
        (first, job),
        timeout=max(0, deadline - time.monotonic()),
        return_when=FIRST_COMPLETED,
    )
    if first in done and first.exception() is None:
        line, row = first.result()
        if row != {"event": "connected"} and not (
            isinstance(row, dict)
            and row.keys() == {"event", "binding_sha256"}
            and row["event"] == "connected"
            and isinstance(row["binding_sha256"], str)
            and len(row["binding_sha256"]) == 64
        ):
            raise ValueError
        sys.stdout.buffer.write(line)
        sys.stdout.buffer.flush()
        return

    # Channel closure can precede delivery of the SDK exception to the Future.
    # Only the original GATT call can attest a board rejection.
    try:
        job.result(timeout=max(0, deadline - time.monotonic()))
    except sdk.NrfixError as error:
        kind = getattr(error, "kind", None)
        if kind == "Rejected" and type(error) is not getattr(
            sdk, "RejectedError", None
        ):
            kind = None
        fields = admission_fields(kind, getattr(error, "status", None))
        print(json.dumps({"event": "admission-failed", **fields}), flush=True)
        raise
    raise RuntimeError("GATT ended before Connected")


def interrupted_hold(sdk, lease, channel, args, image):
    from concurrent.futures import ThreadPoolExecutor

    token = sdk.CancellationToken()
    cancel = args["scene"] == "held-cancel"
    resolving = args["scene"] == "resolve-timeout"
    expected = sdk.CancelledError if cancel else sdk.TimeoutError
    if resolving:
        expected = sdk.UnconfirmedError
    end = time.monotonic() + 35
    with ThreadPoolExecutor(max_workers=2) as pool:
        job = pool.submit(
            lease.gatt,
            args["port"],
            image,
            channel,
            seconds=30,
            expect_snapshot=args["snapshot"],
            cancel=token,
        )
        try:
            held_admission(sdk, pool, job, channel, end)
            # Only the dedicated UART omission experiment can release the held ticket.
            channel.send(command(max(0, end - time.monotonic())))
            if event(channel, end) != {"event": "armed", "sequence": 1}:
                raise ValueError
            held = event(channel, end)
            if held["event"] != "held" or held["sequence"] != 1:
                raise ValueError
            start = time.monotonic_ns()
            try:
                lease.close()
            except sdk.BusyError as error:
                if error.kind != "InUse":
                    raise
            else:
                raise RuntimeError("lease closed during held operation")
            if cancel:
                token.cancel()
            if resolving:
                release = command(max(0, end - time.monotonic()))
                if json.loads(release) != {
                    "op": "release",
                    "ticket_sha256": held["ticket_sha256"],
                }:
                    raise ValueError
                release_started = time.monotonic_ns()
                channel.send(release)
            try:
                job.result(timeout=9 if resolving else 6)
            except expected as error:
                if type(error) is not expected:
                    raise
                ended = time.monotonic_ns()
                stopped = {
                    "event": "stopped",
                    "ticket_sha256": held["ticket_sha256"],
                    "exception": type(error).__name__,
                    "kind": error.kind,
                    "busy_close_refused": True,
                    "elapsed_ms": (ended - start) // 1_000_000,
                }
                if resolving:
                    if (
                        error.kind != "Unconfirmed"
                        or error.operation != "RESOLVE"
                        or type(error.cause) is not sdk.TimeoutError
                        or error.cause is not error.__cause__
                        or error.cause.kind != "Timeout"
                    ):
                        raise
                    stopped.update(
                        operation=error.operation,
                        cause=error.cause.kind,
                        release_elapsed_ms=(ended - release_started) // 1_000_000,
                    )
            else:
                raise RuntimeError("unexpected GATT success")
        finally:
            channel.close()
    lease.verify()
    print(json.dumps(stopped), flush=True)
    session = args["session_id"]
    if json.loads(command(40)) != {"disposed": session}:
        raise ValueError
    # The next inspection would discard the retained operation. Only inspect
    # may report the expected NotIdle below.
    verify = lease.verify_resolution if resolving else lease.verify_hold_expiry
    try:
        proof = verify(
            args["port"], image, ticket_sha256=stopped["ticket_sha256"], timeout_ms=5000
        )
    except sdk.NrfixError as error:
        key = "resolution_error" if resolving else "expiry_error"
        print(json.dumps({key: error.kind}), flush=True)
        raise
    if type(proof) is not dict:
        raise TypeError("expected an operation receipt")
    if resolving:
        try:
            verify(
                args["port"],
                image,
                ticket_sha256=stopped["ticket_sha256"],
                timeout_ms=5000,
            )
        except sdk.FaultError as error:
            if type(error) is not sdk.FaultError or error.kind != "Fault":
                raise
        else:
            raise RuntimeError("resolution diagnostic reused")
        proof = {"resolution": proof, "consumed": True}
    print(json.dumps(proof), flush=True)
    try:
        lease.inspect(args["port"], image)
    except sdk.NrfixError as error:
        if error.kind != "NotIdle":
            raise
    else:
        raise RuntimeError("unexpected early closure")
    print(json.dumps({"pending": session, "kind": "NotIdle"}), flush=True)
    if json.loads(command(140)) != {"inspect": session}:
        raise ValueError
    lease.verify()
    return lease.inspect(args["port"], image)


def main():
    if not (sys.flags.isolated and sys.flags.no_site and sys.dont_write_bytecode):
        raise RuntimeError("isolated worker required")
    sys.path.insert(0, os.getcwd())
    import nrfix

    os.set_blocking(0, False)
    request = json.loads(command())
    session = request["session_id"]
    port = request["port"]
    image = nrfix.VerifiedImage.load(request["build"], request["pin"])
    channel = None if request["scene"] == "read-once" else nrfix.GattChannel()
    resolving = request["scene"] == "resolve-timeout"
    held = resolving or request["scene"] in ("held-cancel", "held-timeout")
    if held:
        # Older candidates must fail before acquiring a lease or entering GATT.
        for name in (
            "CancellationToken",
            "CancelledError",
            "BusyError",
            "TimeoutError",
            "NrfixError",
        ):
            getattr(nrfix, name)
        method = "verify_resolution" if resolving else "verify_hold_expiry"
        if not callable(getattr(nrfix.DeviceLease, method, None)):
            raise RuntimeError("missing DeviceLease diagnostic")
        fields = {"before", "requested", "after"}
        if resolving:
            fields.add("decision")
            for name in ("FaultError", "UnconfirmedError"):
                getattr(nrfix, name)
        proof = nrfix.ResolutionProof if resolving else nrfix.HoldExpiryProof
        if not fields <= proof.__required_keys__:
            raise RuntimeError("incomplete diagnostic API")
    with nrfix.DeviceLease.acquire(request["serial"]) as lease:
        before = lease.inspect(port, image)
        if (
            before["idle"] is not True
            or before["observation_enabled"] is not False
            or before["snapshot_sha256"] != request["snapshot"]
        ):
            raise ValueError
        print(json.dumps({"session_id": session, "before": before}), flush=True)
        if json.loads(command()) != {"serve": session}:
            raise ValueError
        print(json.dumps({"serving": session}), flush=True)
        if held:
            after = interrupted_hold(nrfix, lease, channel, request, image)
        else:
            cycle = (
                lease.serve_once(port, image, seconds=30)
                if channel is None
                else gatt(lease, channel, request, image)
            )
            after = lease.inspect(port, image)
            if json.loads(command(40)) != {"disposed": session}:
                raise ValueError
    receipt = {"session_id": session, "after": after}
    if held:
        with nrfix.DeviceLease.acquire(request["serial"]) as fresh:
            receipt["reacquired"] = fresh.inspect(port, image)
    else:
        receipt["cycle"] = cycle
    print(json.dumps(receipt), flush=True)


if __name__ == "__main__":
    main()
