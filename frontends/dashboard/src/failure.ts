import type { PlatformErrorDetails, Platform } from "@blengine/tauri/commands";

/**
 * The platform's own diagnosis, rendered the way the engine renders it.
 *
 * `PlatformErrorDetails::identity()` in `crates/bleng-core` is the one rule: the platform's
 * `name/code` (or the name alone, or `code <code>`), the numeric status only when nothing named
 * the failure, and the ATT code last — `Apple CBATTErrorDomain/14, att 14`. The daemon's error
 * frame, a Tauri failure and the React Native bridge carry the same facts in a `platform` field,
 * so the window composes the same words here instead of inventing a second vocabulary for one
 * failure.
 *
 * Returns `null` when the platform reported nothing assertable: the suffix then adds nothing
 * rather than replacing the message with an empty marker.
 */
export function platformIdentity(
  platform: PlatformErrorDetails | null | undefined,
): string | null {
  if (!platform) {
    return null;
  }
  const named =
    platform.name !== null && platform.code !== null
      ? `${platform.name}/${platform.code}`
      : platform.name ?? (platform.code !== null ? `code ${platform.code}` : null);
  const status = named === null && platform.status !== null ? `status ${platform.status}` : null;
  const att = platform.attCode !== null ? `att ${platform.attCode}` : null;
  const parts = [named, status, att].filter((part): part is string => part !== null);
  if (parts.length === 0) {
    return null;
  }
  return `${platformName(platform.platform)} ${parts.join(", ")}`;
}

/**
 * The display name of a platform, not its wire spelling.
 *
 * The wire says `apple`; every human sentence in this project (the daemon's `message`, the RN
 * App, the reports) says `Apple`. Keeping one casing for one platform is what makes two carriers
 * print the same line for the same failure.
 */
function platformName(platform: Platform): string {
  switch (platform) {
    case "apple":
      return "Apple";
    case "android":
      return "Android";
    case "windows":
      return "Windows";
    case "linux":
      return "Linux";
    case "test":
      return "Test";
  }
}
