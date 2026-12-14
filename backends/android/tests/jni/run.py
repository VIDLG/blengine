"""Exercise the compiled Android disconnect seam on a host JVM without a radio."""

import argparse
import os
import subprocess
import sys
from pathlib import Path
from tempfile import TemporaryDirectory


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("android_jar", type=Path)
    args = parser.parse_args()
    jar = args.android_jar.resolve(strict=True)
    fixtures = Path(__file__).resolve().parent
    backend = fixtures.parents[1]
    seam = backend / "java/dev/blengine/bleng/rust/BlengSeam.java"
    target = backend.parents[1] / "target/disconnect-jni"
    subprocess.run(
        [
            "cargo",
            "rustc",
            "--frozen",
            "--target-dir",
            target,
            "--lib",
            "--crate-type",
            "cdylib",
            "--",
            "--cfg",
            "test",
            "--allow",
            "unused-imports",
            "--allow",
            "dead-code",
        ],
        cwd=backend,
        check=True,
    )
    suffix = "dylib" if sys.platform == "darwin" else "so"
    library = target / "debug" / f"libbleng_backend_android.{suffix}"
    with TemporaryDirectory(dir=target) as classes:
        # Compile against the SDK alone. Only the host JVM should see replacement classes.
        javac = ["javac", "-proc:none", "-d", classes, "-classpath"]
        subprocess.run([*javac, jar, seam], check=True)
        classpath = os.pathsep.join([classes, str(jar)])
        subprocess.run(
            [*javac, classpath, *sorted(fixtures.glob("*.java"))], check=True
        )
        subprocess.run(
            ["java", "-Xcheck:jni", "-cp", classpath, "DisconnectProbe", library],
            check=True,
            timeout=15,
        )


if __name__ == "__main__":
    main()
