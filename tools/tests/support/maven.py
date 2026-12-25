"""Synthetic Maven artifacts for packaging and release-note tests."""

import hashlib
from pathlib import Path


def write_maven_repo(root: Path, coordinates: list[tuple[str, str, str]]) -> None:
    """Write the minimum repository layout for each (group, artifact, version)."""
    for group, artifact, version in coordinates:
        directory = root.joinpath(*group.split("."), artifact, version)
        directory.mkdir(parents=True, exist_ok=True)
        (directory / f"{artifact}-{version}.pom").write_text(
            f"<project><artifactId>{artifact}</artifactId></project>\n",
            encoding="utf-8",
        )
        (directory / f"{artifact}-{version}.module").write_text(
            "{}\n", encoding="utf-8"
        )
        aar_bytes = b"not really an aar"
        (directory / f"{artifact}-{version}.aar").write_bytes(aar_bytes)
        (directory / f"{artifact}-{version}.aar.sha256").write_text(
            hashlib.sha256(aar_bytes).hexdigest(), encoding="utf-8"
        )
