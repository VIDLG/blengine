"""Synthetic Maven artifacts for packaging and release-note tests."""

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
        (directory / f"{artifact}-{version}.aar").write_bytes(b"not really an aar")
        (directory / f"{artifact}-{version}.aar.sha256").write_text(
            "0" * 64, encoding="utf-8"
        )
