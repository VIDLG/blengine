/**
 * Unified cross-platform BLE Central surface for `tauri-plugin-bleng` (`@blengine/tauri`).
 *
 * Matches `@blengine/react-native` 1:1 (`createBlengCentral()`, `BlengCentral`, `Bleng*` types,
 * `BlengOperationError`, `BLENG_ERROR_CODES`, `failureReason`, `run`, `shareLane`,
 * `watchAdapter`, `watchEnd`) so shared TypeScript application code runs identically across
 * Tauri desktop and React Native mobile.
 *
 * Low-level Tauri IPC commands (`COMMANDS`, `PLUGIN_NAME`, `checkPermissions`, `requestPermissions`,
 * raw string-handle operations) live under `@blengine/tauri/commands`.
 */

export * from "./bleng-types";
export {
  BlengOperationError,
  isBlengError,
  isBlengTimeout,
} from "./errors";
export { BLENG_ERROR_CODES, failureReason } from "./reason";
export { closeBlengCentral, createBlengCentral, getBlengCentral } from "./central";
export { shareLane } from "./share";
export type { ShareableLane, SharedLane, ShareLaneOptions } from "./share";
export { DEFAULT_OPERATION_TIMEOUT_MS, run } from "./transport";
export type { AbortSignalLike, BlengRunOptions } from "./transport";
export { watchAdapter, watchEnd } from "./watch";
export type { StopWatching } from "./watch";
