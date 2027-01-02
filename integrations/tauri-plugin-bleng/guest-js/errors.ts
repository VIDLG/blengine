import type {
  BlengErrorCode,
  BlengFailureInfo,
  BlengPlatformDetails,
} from "./bleng-types";
import { failureReason } from "./reason";
import type { Failure, FailureDomain, PlatformErrorDetails } from "./types";

function toBlengPlatformDetails(
  platform: PlatformErrorDetails | BlengPlatformDetails,
): BlengPlatformDetails {
  const details: BlengPlatformDetails = { platform: platform.platform };
  if (platform.code != null) details.code = platform.code;
  if (platform.name != null) details.name = platform.name;
  if (platform.message != null) details.message = platform.message;
  if (platform.status != null) details.status = platform.status;
  if (platform.attCode != null) details.attCode = platform.attCode;
  return details;
}

export function toBlengFailureInfo(failure: Failure | BlengFailureInfo): BlengFailureInfo {
  const info: BlengFailureInfo = {
    domain: failure.domain,
    code: failure.code,
    message: failure.message,
  };
  if (failure.platform !== undefined) {
    info.platform = toBlengPlatformDetails(failure.platform);
  }
  return info;
}

/**
 * Structured error thrown by `@blengine/tauri` commands, `BlengCentral`, and validation.
 *
 * Extends `Error` so stack traces and error boundaries work out of the box while matching
 * `@blengine/react-native`'s `BlengOperationError` (`failure`, `code`, `reason`, `domain`,
 * `platform`, `isTimeout`) identically.
 */
export class BlengError extends Error {
  readonly domain: FailureDomain;
  readonly code: BlengErrorCode;
  readonly failure: BlengFailureInfo;

  constructor(failure: Failure | BlengFailureInfo) {
    super(failure.message);
    this.name = "BlengOperationError";
    this.domain = failure.domain;
    this.code = failure.code;
    this.failure = toBlengFailureInfo(failure);
    Object.setPrototypeOf(this, new.target.prototype);
  }

  get platform(): BlengPlatformDetails | undefined {
    return this.failure.platform;
  }

  /** Stable English sentence for display/logs; never use it for control flow. */
  get reason(): string {
    return failureReason(this.failure);
  }

  /** True when this error is a caller wait deadline (`bleng.timeout`). */
  get isTimeout(): boolean {
    return this.code === "bleng.timeout";
  }
}

/** Cross-platform alias matching `@blengine/react-native`'s `BlengOperationError`. */
export { BlengError as BlengOperationError };

/** True when `error` is a {@link BlengError} / {@link BlengOperationError} raised by this package. */
export function isBlengError(error: unknown): error is BlengError {
  return error instanceof BlengError;
}

/**
 * True when `error` reports a caller wait deadline (`bleng.timeout`).
 *
 * Matches both {@link BlengError} instances and plain serialized {@link Failure} objects.
 */
export function isBlengTimeout(error: unknown): boolean {
  return isFailure(error) && error.code === "bleng.timeout";
}

/**
 * Narrow a caught rejection to a {@link Failure}.
 *
 * Matches both {@link BlengError} instances and plain serialized failure objects.
 */
export function isFailure(error: unknown): error is Failure {
  return (
    typeof error === "object" &&
    error !== null &&
    typeof (error as Failure).code === "string" &&
    typeof (error as Failure).domain === "string" &&
    typeof (error as Failure).message === "string"
  );
}

/** Alias for {@link isBlengTimeout}: `bleng.timeout` is the caller's own idle bound, never a statement about the link. */
export function isIdle(error: unknown): boolean {
  return isBlengTimeout(error);
}
