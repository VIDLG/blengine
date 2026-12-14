import { isBlengTimeout } from "@blengine/tauri-bleng";

// Idle periods are unlimited. Bound only consecutive premature timeouts from a broken host.
const MAX_EARLY_TIMEOUTS = 3;

export async function observeRetained<T>(
  current: () => boolean,
  pull: (timeoutMs: number) => Promise<T>,
  received: (value: T) => void,
  lost: (error: unknown) => void,
  timeoutMs = 30_000,
): Promise<void> {
  let early = 0;
  while (current()) {
    const started = performance.now();
    let value: T;
    try {
      value = await pull(timeoutMs);
    } catch (error) {
      if (!current()) return;
      if (isBlengTimeout(error)) {
        // Allow timer granularity and clock differences across the IPC boundary.
        early = performance.now() - started < timeoutMs / 2 ? early + 1 : 0;
        if (early < MAX_EARLY_TIMEOUTS) continue;
      }
      lost(error);
      return;
    }
    if (current()) received(value);
    return;
  }
}
