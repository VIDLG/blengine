import type { Failure, FailureDomain, PlatformErrorDetails } from "./types";

/**
 * Structured error thrown by `@blengine/tauri-bleng` commands and validation.
 *
 * Extends `Error` so stack traces and error boundaries work out of the box while implementing
 * {@link Failure} (`domain`, `code`, `message`, optional `platform`).
 */
export class BlengError extends Error implements Failure {
  readonly domain: FailureDomain;
  readonly code: string;
  readonly platform?: PlatformErrorDetails;

  constructor(failure: Failure) {
    super(failure.message);
    this.name = "BlengError";
    this.domain = failure.domain;
    this.code = failure.code;
    if (failure.platform !== undefined) {
      this.platform = failure.platform;
    }
    Object.setPrototypeOf(this, new.target.prototype);
  }

  /** True when this error is a caller wait deadline (`bleng.timeout`). */
  get isTimeout(): boolean {
    return this.code === "bleng.timeout";
  }
}

/** True when `error` is a {@link BlengError} raised by this package. */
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
