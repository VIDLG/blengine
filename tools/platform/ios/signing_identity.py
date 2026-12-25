"""Read-only correlation of valid signing identities with public certificate OUs."""

from __future__ import annotations

import argparse
import hashlib
import os
import re
import shutil
import signal
import ssl
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]


def _run(command: list[str]) -> str:
    result = subprocess.run(
        command,
        stdin=subprocess.DEVNULL,
        capture_output=True,
        text=True,
        check=False,
        timeout=30,
    )
    if result.returncode:
        raise RuntimeError(
            f"read-only signing query failed (exit {result.returncode}): "
            f"{Path(command[0]).name} {command[1]}: {result.stderr.strip()}"
        )
    return result.stdout


def visible_development_identities(
    security: str, openssl: str, *, keychain: str | None = None
) -> tuple[int, dict[str, str]]:
    """Return visible identity count and fingerprint→Team from certificate OU only.

    A public certificate alone is insufficient: its DER SHA-1 must occur in the
    current valid identity enumeration in the same keychain scope. This does not
    attempt signing, unlock a keychain or prove private-key access.
    """
    scope = [keychain] if keychain is not None else []
    identities = _run([security, "find-identity", "-v", "-p", "codesigning", *scope])
    count = re.search(r"^\s*(\d+) valid identities found\s*$", identities, re.MULTILINE)
    entries = re.findall(
        r'^\s*\d+\)\s+([A-Fa-f0-9]{40})\s+"([^"\n]+)"\s*$',
        identities,
        re.MULTILINE,
    )
    if count is None or int(count.group(1)) == 0 or not entries:
        raise RuntimeError(
            "no visible valid code-signing identity in the queried keychain scope; "
            "this does not establish absence of public certificates or key usability"
        )
    development = {
        fingerprint.upper()
        for fingerprint, name in entries
        if name.startswith("Apple Development:")
    }
    certificates = _run(
        [security, "find-certificate", "-a", "-c", "Apple Development", "-p", *scope]
    )
    teams: dict[str, str] = {}
    for pem in re.findall(
        r"-----BEGIN CERTIFICATE-----.*?-----END CERTIFICATE-----",
        certificates,
        re.DOTALL,
    ):
        der = ssl.PEM_cert_to_DER_cert(pem)
        fingerprint = hashlib.sha1(der, usedforsecurity=False).hexdigest().upper()
        if fingerprint not in development or fingerprint in teams:
            continue
        # Only public certificate material is written; never export a private key.
        with tempfile.TemporaryDirectory(prefix="bleng-signing-certificate-") as root:
            certificate = Path(root) / "public.pem"
            certificate.write_text(pem + "\n", encoding="ascii")
            subject = _run(
                [
                    openssl,
                    "x509",
                    "-noout",
                    "-subject",
                    "-nameopt",
                    "sep_multiline,oid,utf8",
                    "-in",
                    str(certificate),
                ]
            )
        ous = re.findall(
            r"^[ \t]*2\.5\.4\.11[ \t]*=[ \t]*(.*?)[ \t]*$",
            subject,
            re.MULTILINE,
        )
        if len(ous) != 1 or re.fullmatch(r"[A-Z0-9]{10}", ous[0]) is None:
            raise RuntimeError(
                "matching valid identity's public certificate must have exactly one "
                "10-character Team OU (2.5.4.11); CN is not a Team fallback"
            )
        teams[fingerprint] = ous[0]
    return int(count.group(1)), teams


def run_signed_build(
    command: list[str],
    log: Path,
    *,
    env: dict[str, str] | None = None,
    cwd: Path | None = None,
    timeout: float = 600.0,
) -> None:
    """Run a signed Apple build without inheriting a TTY or reading passwords."""
    log.parent.mkdir(parents=True, exist_ok=True)
    with log.open("w", encoding="utf-8") as output:
        process = subprocess.Popen(
            command,
            cwd=cwd or ROOT,
            env=env,
            stdin=subprocess.DEVNULL,
            stdout=output,
            stderr=subprocess.STDOUT,
            start_new_session=True,
        )
        deadline = time.monotonic() + timeout
        try:
            while True:
                remaining = deadline - time.monotonic()
                if remaining <= 0:
                    raise TimeoutError(f"signed Apple build timed out; log: {log}")
                try:
                    returncode = process.wait(timeout=min(30, remaining))
                    break
                except subprocess.TimeoutExpired:
                    print("apple_bleng_ios_signing=still_building", flush=True)
        finally:
            if process.poll() is None:
                try:
                    os.killpg(process.pid, signal.SIGTERM)
                except ProcessLookupError:
                    pass
                try:
                    process.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    try:
                        os.killpg(process.pid, signal.SIGKILL)
                    except ProcessLookupError:
                        pass
                    process.wait()
    if returncode != 0:
        lines = log.read_text(encoding="utf-8", errors="replace").splitlines()
        print("\n".join(lines[-25:]), file=sys.stderr)
        raise RuntimeError(
            f"signed Apple build failed (exit {returncode}); log: {log}. "
            "Unlock the login keychain locally if signing requires authentication"
        )


def unlock_login_keychain() -> None:
    """Interactively unlock the macOS login keychain (human-only, never takes a password arg)."""
    security = shutil.which("security")
    if security is None:
        raise RuntimeError("missing macOS security executable")
    subprocess.run(
        [
            security,
            "unlock-keychain",
            str(Path.home() / "Library/Keychains/login.keychain-db"),
        ],
        check=True,
    )


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("command", choices=("unlock-keychain",))
    args = parser.parse_args()
    if args.command == "unlock-keychain":
        unlock_login_keychain()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
