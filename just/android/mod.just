# Android host toolchain, AVD/emulator, device selection, and stale-lease recovery.
set working-directory := "../.."

android_run := "pixi run -e android"

# Install/bootstrap the managed Android SDK components.
bootstrap:
    {{ android_run }} python -m tools.platform.android.toolchain install

# Verify the local Android SDK/NDK/ADB installation.
doctor:
    {{ android_run }} python -m tools.platform.android.toolchain verify

# Print resolved Android SDK/NDK/ADB paths and versions.
report:
    {{ android_run }} python -m tools.platform.android.toolchain report

# Report or require the Android device selected for instrumentation/RF tests.
device mode="auto":
    {{ android_run }} python -m tools.platform.android.toolchain device-select --mode {{ quote(mode) }}

# Audited escape hatch for a stale phone lease left by a dead run; refuses a live owner.
[positional-arguments]
release-stale-lease +args:
    {{ android_run }} python -m tools.platform.android.release_stale_lease "$@"

# Create the managed Android Virtual Device.
avd-bootstrap:
    {{ android_run }} python -m tools.platform.android.toolchain avd-create

# Start the managed Android emulator.
emulator-start:
    {{ android_run }} python -m tools.platform.android.toolchain emulator-start

# Stop the managed Android emulator.
emulator-stop:
    {{ android_run }} python -m tools.platform.android.toolchain emulator-stop
