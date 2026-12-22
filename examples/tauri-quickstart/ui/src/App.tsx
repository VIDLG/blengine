import {
  Badge,
  Banner,
  Button,
  Card,
  Divider,
  EmptyState,
  Heading,
  HStack,
  Text,
  VStack,
} from "@astryxdesign/core";
import * as stylex from "@stylexjs/stylex";
import { useCallback, useEffect, useRef, useState } from "react";

import {
  beginConnect,
  beginDisconnect,
  beginScan,
  checkPermissions,
  initialize,
  isFailure,
  isIdle,
  requestPermissions,
  watchEnd,
  type PermissionsView,
  type ScanEvent,
  type StartView,
  type StopListening,
} from "@blengine/tauri-bleng";

/**
 * The smallest honest use of the adapter: initialize once, scan, connect to a row, disconnect.
 *
 * Everything on screen is an Astryx component and every rule is StyleX (`stylex.create` passed
 * through the component's `xstyle` prop), so the sample is the same stack as the product UI and
 * carries no hand-written CSS. The BLE side is the guest package's typed surface — the same
 * functions an integrator calls; there is no scene apparatus and no frame protocol, because those
 * belong to the workbench (`tests/consumers/tauri-bleng`).
 */

/** One advertisement the page keeps; a peer is collapsed to its first sighting. */
interface Peer {
  peripheral: string;
  name: string | null;
  rssi: number | null;
}

/** How long one pull waits before it counts as "nothing yet" (`bleng.timeout`). */
const PULL_TIMEOUT_MS = 5_000;

const styles = stylex.create({
  page: {
    minHeight: "100dvh",
    maxWidth: 760,
    marginInline: "auto",
    paddingInline: 20,
    paddingBlock: 28,
  },
  hero: {
    backgroundColor: "var(--color-background-teal)",
    // StyleX has no `border` shorthand: the three longhands are the supported form.
    borderWidth: 1,
    borderStyle: "solid",
    borderColor: "var(--color-border)",
    borderRadius: 16,
    padding: 20,
  },
  header: {
    alignItems: "center",
    flexWrap: "wrap",
  },
  factLabel: {
    display: "block",
    flexShrink: 0,
    width: 96,
  },
});

/** `bleng.timeout` is a quiet lane, not a failure; anything else is the adapter's answer. */
function failureText(error: unknown): string {
  return isFailure(error)
    ? `${error.domain}/${error.code}: ${error.message}`
    : String(error);
}

function describePeer(peer: Peer): string {
  const rssi = peer.rssi === null ? "rssi ?" : `rssi ${peer.rssi}`;
  return `${peer.name ?? "(unnamed)"} · ${peer.peripheral} · ${rssi}`;
}

export default function App() {
  const [status, setStatus] = useState<StartView | null>(null);
  // The OS runtime permission on its own, so the row can report a grant made after `initialize`.
  const [permission, setPermission] = useState<PermissionsView | null>(null);
  const [peers, setPeers] = useState<Peer[]>([]);
  const [connection, setConnection] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState("starting…");
  const [error, setError] = useState<string | null>(null);
  const stopEndWatchRef = useRef<StopListening | null>(null);

  useEffect(() => {
    return () => {
      stopEndWatchRef.current?.();
      stopEndWatchRef.current = null;
    };
  }, []);

  useEffect(() => {
    let cancelled = false;
    initialize().then(
      (view) => {
        if (!cancelled) {
          setStatus(view);
          setMessage("");
        }
      },
      (rejection: unknown) => {
        if (!cancelled) {
          setError(failureText(rejection));
          setMessage("");
        }
      },
    );
    return () => {
      cancelled = true;
    };
  }, []);

  // No dialog: the adapter snapshot carries the same word, but only as it was observed at
  // initialization, and the permission is the one fact that can change while the app runs.
  useEffect(() => {
    let cancelled = false;
    checkPermissions()
      .then((view) => {
        if (!cancelled) setPermission(view);
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, []);

  const scan = useCallback(async () => {
    setPeers([]);
    setError(null);
    setBusy(true);
    setMessage("scanning…");
    try {
      // Asking is idempotent: a grant answers at once, a definitive denial answers without a
      // dialog, and only the two prompt states actually raise one.
      const asked = await requestPermissions();
      setPermission(asked);
      if (asked.state === "denied") {
        setError("Bluetooth permission is denied: allow it in the system settings.");
        setMessage("");
        return;
      }
      const lane = await beginScan({ millis: 10_000 });
      const started = await lane.waitUntilStarted();
      setMessage(`scanning ${started.session}`);
      for (;;) {
        let event: ScanEvent;
        try {
          event = await lane.nextEvent(PULL_TIMEOUT_MS);
        } catch (rejection) {
          if (isIdle(rejection)) {
            continue;
          }
          throw rejection;
        }
        if (event.kind === "ended") {
          setMessage(`scan ended (${event.reason})`);
          break;
        }
        const { peripheral, name, rssi } = event;
        setPeers((current) =>
          current.some((peer) => peer.peripheral === peripheral)
            ? current
            : [...current, { peripheral, name, rssi }],
        );
      }
    } catch (rejection) {
      setError(failureText(rejection));
    } finally {
      setBusy(false);
    }
  }, []);

  const connect = useCallback(async (peer: Peer) => {
    setError(null);
    setBusy(true);
    setMessage(`connecting to ${peer.peripheral}…`);
    try {
      const link = await beginConnect(peer.peripheral);
      const view = await link.wait();
      stopEndWatchRef.current?.();
      stopEndWatchRef.current = null;
      setConnection(view.connection);
      setMessage(`connected ${view.connection}`);
      // The link's end is a retained fact, so watching resolves even if the peer drops before we ask.
      const stop = await watchEnd(view.connection, (end) => {
        setConnection((current) => (current === view.connection ? null : current));
        setMessage(
          `link ended by ${end.reason}` + (end.message === null ? "" : `: ${end.message}`),
        );
      });
      stopEndWatchRef.current = stop;
    } catch (rejection) {
      setError(failureText(rejection));
    } finally {
      setBusy(false);
    }
  }, []);

  const disconnect = useCallback(async (id: string) => {
    setError(null);
    setBusy(true);
    try {
      const capability = await beginDisconnect(id);
      await capability.wait();
      stopEndWatchRef.current?.();
      stopEndWatchRef.current = null;
      setConnection((current) => (current === id ? null : current));
      setMessage(`disconnected ${id}`);
    } catch (rejection) {
      setError(failureText(rejection));
    } finally {
      setBusy(false);
    }
  }, []);

  return (
    <VStack gap={4} xstyle={styles.page}>
      <VStack gap={2} xstyle={styles.hero}>
        <HStack gap={3} xstyle={styles.header}>
          <Heading level={1}>BLEngine quickstart</Heading>
          <Badge
            variant={connection === null ? "warning" : "success"}
            label={connection === null ? "no link" : "linked"}
          />
          <Text type="code" color="secondary">
            sample · dark
          </Text>
        </HStack>
        <Text color="secondary">
          React + Astryx over the guest package&apos;s typed API. The workbench&apos;s dashboard is
          not embedded here: a sample should stay small enough to read.
        </Text>
      </VStack>

      {error === null ? null : (
        <Banner status="error" title="The owner refused the operation" description={error} />
      )}

      <Card padding={4}>
        <VStack gap={2}>
          <Heading level={3}>Owner</Heading>
          <HStack gap={2}>
            <Text color="secondary" xstyle={styles.factLabel}>
              contract
            </Text>
            <Text type="code">
              {status === null ? "—" : `v${status.contractVersion}`}
            </Text>
          </HStack>
          <HStack gap={2}>
            <Text color="secondary" xstyle={styles.factLabel}>
              platform
            </Text>
            <Text type="code">{status?.platform ?? "—"}</Text>
          </HStack>
          <HStack gap={2}>
            <Text color="secondary" xstyle={styles.factLabel}>
              adapter
            </Text>
            <Text type="code">{status?.adapter.state ?? "—"}</Text>
          </HStack>
          <HStack gap={2}>
            <Text color="secondary" xstyle={styles.factLabel}>
              scan auth
            </Text>
            <Text type="code">{permission?.state ?? status?.adapter.scanAuthorization ?? "—"}</Text>
          </HStack>
          <Divider />
          <HStack gap={2}>
            <Button
              size="sm"
              label="Scan 10 s"
              isDisabled={busy}
              onClick={() => void scan()}
            />
            <Button
              size="sm"
              variant="secondary"
              label="Disconnect"
              isDisabled={busy || connection === null}
              onClick={() => {
                if (connection !== null) {
                  void disconnect(connection);
                }
              }}
            />
            <Text type="code" color="secondary">
              {message}
            </Text>
          </HStack>
        </VStack>
      </Card>

      <Card padding={4}>
        <VStack gap={2}>
          <Heading level={3}>Advertisements</Heading>
          {peers.length === 0 ? (
            <EmptyState
              title="No peer yet"
              description="Power on a nearby BLE peripheral, then press Scan."
            />
          ) : (
            <VStack gap={2}>
              {peers.map((peer) => (
                <Button
                  key={peer.peripheral}
                  size="sm"
                  variant="secondary"
                  label={describePeer(peer)}
                  isDisabled={busy || connection !== null}
                  onClick={() => void connect(peer)}
                />
              ))}
            </VStack>
          )}
        </VStack>
      </Card>
    </VStack>
  );
}
