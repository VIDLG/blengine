import { spawn } from "node:child_process";
import { mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

/**
 * A `bleng-desktop serve` daemon on an ephemeral loopback port, for the browser suite.
 *
 * The daemon mints a per-install token, writes it `0600`, and prints the URL to open with the
 * token in the fragment — the same thing a person copies. The fixture reads that line instead of
 * guessing the port, so tests never collide with a running daemon, and nothing here owns the
 * daemon's internals: it is the published CLI started the documented way.
 */

const READY = /serve: open (http:\/\/\S+)/;
const STARTUP_TIMEOUT_MS = 20_000;

const here = dirname(fileURLToPath(import.meta.url));
// tests/consumers/desktop/e2e → repo root
const repoRoot = resolve(here, "../../../..");

export interface Daemon {
  /** `http://127.0.0.1:PORT/#token=…`, ready for `page.goto`. */
  url: string;
  /** Everything the daemon wrote, for failure messages. */
  output(): string;
  stop(): Promise<void>;
}

/** The `bleng-desktop` binary the Rust build produced, honouring `CARGO_TARGET_DIR`. */
export function daemonBinary(env: NodeJS.ProcessEnv = process.env): string {
  if (env.BLENG_DESKTOP_BIN) {
    return env.BLENG_DESKTOP_BIN;
  }
  const targetDir = env.CARGO_TARGET_DIR ?? join(repoRoot, ".work/cargo-target");
  return join(targetDir, "debug", "bleng-desktop");
}

export async function startDaemon(env: NodeJS.ProcessEnv = process.env): Promise<Daemon> {
  const binary = daemonBinary(env);
  // `fake` unless a run explicitly asks for a real backend. A radio scene plan against `fake`
  // would only prove the plan's own vocabulary, so the switch is explicit rather than inferred.
  const backend = env.BLENG_DESKTOP_BACKEND ?? "fake";
  const tokenFile = join(mkdtempSync(join(tmpdir(), "bleng-consumer-")), "token");
  const child = spawn(
    binary,
    [
      "serve",
      "--no-socket",
      "--http",
      "127.0.0.1:0",
      "--token-file",
      tokenFile,
      "--backend",
      backend,
    ],
    { env, stdio: ["ignore", "pipe", "pipe"] },
  );

  let output = "";
  child.stdout.setEncoding("utf8");
  child.stderr.setEncoding("utf8");
  child.stdout.on("data", (chunk: string) => {
    output += chunk;
  });
  child.stderr.on("data", (chunk: string) => {
    output += chunk;
  });

  const url = await new Promise<string>((resolveUrl, reject) => {
    const timer = setTimeout(() => {
      reject(
        new Error(
          `the daemon did not print its URL within ${STARTUP_TIMEOUT_MS} ms ` +
            `(binary ${binary}). Output so far:\n${output}`,
        ),
      );
    }, STARTUP_TIMEOUT_MS);
    const check = () => {
      const match = READY.exec(output);
      if (match?.[1]) {
        clearTimeout(timer);
        resolveUrl(match[1]);
      }
    };
    child.stdout.on("data", check);
    child.stderr.on("data", check);
    child.on("exit", (code) => {
      clearTimeout(timer);
      reject(
        new Error(
          `the daemon exited with ${code} before serving (binary ${binary}):\n${output}`,
        ),
      );
    });
  });

  return {
    url,
    output: () => output,
    stop: async () => {
      if (child.exitCode !== null || child.signalCode !== null) {
        return;
      }
      child.kill("SIGTERM");
      await new Promise<void>((done) => {
        child.once("exit", () => done());
        setTimeout(() => {
          child.kill("SIGKILL");
          done();
        }, 5_000);
      });
    },
  };
}
