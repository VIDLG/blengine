import {
  Badge,
  Banner,
  Button,
  Card,
  CheckboxInput,
  Heading,
  HStack,
  Text,
  TextInput,
  VStack,
} from "@astryxdesign/core";
import { Suspense, lazy, useEffect, useMemo, useRef, useState } from "react";
import {
  bytesToBase64,
  buildScanFilters,
  encodeText,
  parseHexBytes,
  type ClientRequest,
  type GattCharacteristic,
  type GattService,
} from "@/protocol";
import { ownGet, useDaemon, type ConnectionView, type Daemon, type DaemonState } from "@/useDaemon";
import { isTauri } from "@/transport";
import { PRODUCT_NAME } from "./brand";

const LazySceneHarness = lazy(() =>
  import("@/sceneHarness/SceneHarness").then((module) => ({ default: module.SceneHarness })),
);

const PHASE_LABEL: Record<
  DaemonState["phase"],
  { text: string; tone: "success" | "warning" | "error" }
> = {
  idle: { text: "starting…", tone: "warning" },
  connecting: { text: "connecting…", tone: "warning" },
  connected: { text: "connected", tone: "success" },
  reconnecting: { text: "disconnected — reattaching…", tone: "warning" },
  rejected: { text: "cannot connect — check the daemon and token", tone: "error" },
  stopped: { text: "stopped", tone: "error" },
};

/** A mono-sized value in the accent colour, used for live readings. */
function Value(props: { children: React.ReactNode }) {
  return (
    <Text type="code" color="accent">
      {props.children}
    </Text>
  );
}

function isSceneHarnessRequested(): boolean {
  if (typeof window === "undefined") {
    return false;
  }
  const flagged = (window as { __BLENG_SCENE_HARNESS__?: unknown }).__BLENG_SCENE_HARNESS__;
  if (flagged === true) {
    return true;
  }
  const search = new URLSearchParams(window.location.search);
  if (search.get("harness") === "scene") {
    return true;
  }
  return window.location.hash.includes("harness=scene");
}

function DaemonApp() {
  const { token, state, send, select } = useDaemon();
  return <Workbench token={token} state={state} send={send} select={select} />;
}

export default function App() {
  const [harnessMode, setHarnessMode] = useState<boolean>(isSceneHarnessRequested);
  const [harnessEpoch, setHarnessEpoch] = useState<number>(0);
  const harnessEpochRef = useRef<number>(0);

  useEffect(() => {
    const win = window as {
      __BLENG_HARNESS_EPOCH__?: number;
    };
    win.__BLENG_HARNESS_EPOCH__ = harnessEpoch;
  }, [harnessEpoch]);

  useEffect(() => {
    const win = window as {
      __BLENG_SCENE_HARNESS__?: unknown;
      __BLENG_SET_MODE__?: (mode: string) => void;
      __BLENG_RESET_HARNESS__?: () => number;
      __BLENG_HARNESS_EPOCH__?: number;
    };
    const apply = (mode: string | undefined) => {
      if (mode === "harness") {
        setHarnessMode(true);
      } else if (mode === "dashboard") {
        setHarnessMode(false);
      }
    };
    win.__BLENG_SET_MODE__ = apply;
    win.__BLENG_RESET_HARNESS__ = () => {
      const next = Math.max(harnessEpochRef.current, win.__BLENG_HARNESS_EPOCH__ ?? 0) + 1;
      harnessEpochRef.current = next;
      setHarnessMode(true);
      setHarnessEpoch(next);
      return next;
    };
    if (win.__BLENG_SCENE_HARNESS__ === true) {
      setHarnessMode(true);
    }
    const onMode = (event: Event) => {
      const detail = (event as CustomEvent<{ mode?: string }>).detail;
      apply(detail?.mode);
    };
    window.addEventListener("bleng:set-mode", onMode);
    return () => {
      window.removeEventListener("bleng:set-mode", onMode);
      delete win.__BLENG_SET_MODE__;
      delete win.__BLENG_RESET_HARNESS__;
    };
  }, []);

  if (harnessMode) {
    return (
      <Suspense fallback={null}>
        <LazySceneHarness key={harnessEpoch} />
      </Suspense>
    );
  }
  return <DaemonApp />;
}

/**
 * The view, with its state injected.
 *
 * `App` owns the transport; this component owns only rendering, so a component test can render
 * a canned `DaemonState` and assert the pinned surface without opening a socket, a webview or an
 * owner. The scene executor drives the same surface in the real window.
 */
export function Workbench(props: Pick<Daemon, "token" | "state" | "send" | "select">) {
  const { token, state, send, select } = props;
  const phase = PHASE_LABEL[state.phase];

  return (
    <div className="page">
      <header className="page-header">
        <Heading level={1}>{PRODUCT_NAME}</Heading>
        <Badge variant={phase.tone} label={phase.text} data-testid="phase" />
      </header>

      {!token && !isTauri() && (
        <Banner
          status="warning"
          title="No token in the URL"
          description={
            <>
              Open the address printed by <Text type="code">bleng-desktop serve</Text> (it ends with{" "}
              <Text type="code">#token=…</Text>).
            </>
          }
        />
      )}

      <main className="sections">
        <HostSection state={state} />
        <ScanSection state={state} send={send} />
        <ConnectionSection state={state} send={send} select={select} />
        <InventorySection state={state} send={send} />
        <LogSection state={state} />
      </main>
    </div>
  );
}

function Section(props: { title: string; children: React.ReactNode }) {
  return (
    <Card padding={4}>
      <VStack gap={2}>
        <Heading level={3}>{props.title}</Heading>
        {props.children}
      </VStack>
    </Card>
  );
}

function HostSection(props: { state: DaemonState }) {
  const { state } = props;
  return (
    <Section title="Host">
      <dl className="kv">
        {state.host && (
          <>
            <dt>
              <Text color="secondary">client</Text>
            </dt>
            <dd>
              <Text type="code">{state.host.client}</Text>
            </dd>
            <dt>
              <Text color="secondary">platform</Text>
            </dt>
            <dd>
              <Text type="code" data-testid="host-platform">
                {state.host.platform}
              </Text>
            </dd>
            <dt>
              <Text color="secondary">contract</Text>
            </dt>
            <dd>
              <Text type="code">{state.host.contract}</Text>
            </dd>
          </>
        )}
        {state.adapter && (
          <>
            <dt>
              <Text color="secondary">adapter</Text>
            </dt>
            <dd>
              <Text type="code" data-testid="adapter-state">
                {state.adapter.state}
              </Text>
            </dd>
            <dt>
              <Text color="secondary">scan auth</Text>
            </dt>
            <dd>
              <Text type="code" data-testid="scan-auth">
                {state.adapter.scanAuth}
              </Text>
            </dd>
            <dt>
              <Text color="secondary">link auth</Text>
            </dt>
            <dd>
              <Text type="code" data-testid="link-auth">
                {state.adapter.linkAuth}
              </Text>
            </dd>
            {state.adapter.name && (
              <>
                <dt>
                  <Text color="secondary">name</Text>
                </dt>
                <dd>
                  <Text type="code" data-testid="adapter-name">
                    {state.adapter.name}
                  </Text>
                </dd>
              </>
            )}
          </>
        )}
        <dt>
          <Text color="secondary">links ended</Text>
        </dt>
        <dd>
          <Text type="code" data-testid="link-ends">
            {state.linkEnds}
          </Text>
        </dd>
      </dl>
    </Section>
  );
}

function ScanSection(props: { state: DaemonState; send: (request: ClientRequest) => void }) {
  const { state, send } = props;
  const [autoConnect, setAutoConnect] = useState(false);
  const [service, setService] = useState("");
  const [namePrefix, setNamePrefix] = useState("");
  const [minRssi, setMinRssi] = useState("");
  const [duplicates, setDuplicates] = useState(false);
  const [companyId, setCompanyId] = useState("");

  // Filters go to the platform's scan predicate, not a post-filter here: an empty
  // field adds no predicate, and an unusable one stops the scan instead of quietly
  // scanning everything.
  const build = useMemo(
    () => buildScanFilters({ service, namePrefix, minRssi, companyId, duplicates }),
    [service, namePrefix, minRssi, companyId, duplicates],
  );
  const filterError = "error" in build ? build.error : null;

  return (
    <Section title="Scan">
      <HStack gap={2} wrap="wrap" align="center">
        <Button
          size="sm"
          label="Scan 5s"
          isDisabled={state.scanning || filterError !== null}
          onClick={() => {
            if ("filters" in build) {
              send({ type: "scanStart", millis: 5000, filters: build.filters });
            }
          }}
        />
        <Button
          size="sm"
          variant="secondary"
          label="Stop"
          isDisabled={!state.scanning || state.scanSession === null}
          onClick={() => send({ type: "scanStop" })}
        />
        <Button
          size="sm"
          variant="secondary"
          label="Watch active scan"
          isDisabled={state.scanning}
          onClick={() => send({ type: "scanWatch" })}
        />
      </HStack>
      <HStack gap={2} wrap="wrap" align="center" data-testid="scan-filters">
        <TextInput
          size="sm"
          width={176}
          label="Service UUID"
          isLabelHidden
          data-testid="scan-service"
          placeholder="service uuid (any)"
          value={service}
          onChange={setService}
        />
        <TextInput
          size="sm"
          width={176}
          label="Name prefix"
          isLabelHidden
          data-testid="scan-name-prefix"
          placeholder="name prefix (any)"
          value={namePrefix}
          onChange={setNamePrefix}
        />
        <TextInput
          size="sm"
          width={128}
          label="Minimum RSSI"
          isLabelHidden
          data-testid="scan-min-rssi"
          placeholder="min rssi (any)"
          value={minRssi}
          onChange={setMinRssi}
        />
        <TextInput
          size="sm"
          width={128}
          label="Company id"
          isLabelHidden
          data-testid="scan-company-id"
          placeholder="company id (any)"
          value={companyId}
          onChange={setCompanyId}
        />
        <CheckboxInput
          size="sm"
          label="Duplicates"
          value={duplicates}
          onChange={setDuplicates}
          description="Report one device more than once instead of collapsing it."
          data-testid="scan-duplicates"
        />
      </HStack>
      <Text color="secondary" data-testid="scan-note">
        {state.note}
      </Text>
      {filterError !== null && (
        <Text type="code" color="secondary" data-testid="scan-filter-error">
          filter: {filterError}
        </Text>
      )}
      <CheckboxInput
        size="sm"
        label="Auto-connect"
        value={autoConnect}
        onChange={setAutoConnect}
        description="Ask for a standing link: connect whenever the peer appears. The platform may refuse."
        data-testid="auto-connect"
      />
      <VStack as="ul" gap={0} className="plain-list">
        {state.advertisements.map((advertisement) => (
          <HStack
            as="li"
            key={advertisement.peripheral}
            gap={2}
            wrap="wrap"
            align="center"
            className="list-row"
            data-testid="advertisement"
          >
            <Text type="code">
              {advertisement.rssi === null ? "?" : `${advertisement.rssi} dBm`}{" "}
              {advertisement.name ?? "(unnamed)"} [{advertisement.services.join(", ")}]
              peripheral={advertisement.peripheral} ×{advertisement.count}
            </Text>
            <Button
              size="sm"
              label="Connect"
              onClick={() =>
                send({
                  type: "connect",
                  peripheral: advertisement.peripheral,
                  autoConnect: autoConnect,
                })
              }
            />
          </HStack>
        ))}
      </VStack>
    </Section>
  );
}

function ConnectionSection(props: {
  state: DaemonState;
  send: (request: ClientRequest) => void;
  select: (connection: string) => void;
}) {
  const { state, send, select } = props;
  const ids = Object.keys(state.connections);
  const active = state.activeConnection;
  const view = active === null ? undefined : ownGet(state.connections, active);

  const pendingBanner =
    state.pending.length === 0 ? null : state.pending.map(({ requestId, peripheral }) => (
      <HStack key={requestId} gap={2} wrap="wrap" align="center" data-testid="pending-operation">
        <Text color="secondary">connecting… {peripheral}</Text>
        <Button
          size="sm"
          variant="secondary"
          label="Cancel"
          onClick={() => send({ type: "cancel", operation: "connect", requestId })}
        />
      </HStack>
    ));

  if (ids.length === 0 || view === undefined) {
    return (
      <Section title="Connection">
        {pendingBanner ?? <Text color="secondary">No connection.</Text>}
      </Section>
    );
  }
  const connection = view.connection;
  return (
    <Section title="Connection">
      {pendingBanner}
      {ids.length > 1 && (
        <HStack gap={2} wrap="wrap" align="center" data-testid="connection-tabs">
          {ids.map((id) => (
            <Button
              key={id}
              size="sm"
              variant={id === connection ? "primary" : "secondary"}
              label={id}
              data-testid="connection-tab"
              onClick={() => select(id)}
            />
          ))}
        </HStack>
      )}
      <Text type="code" data-testid="connection">
        connection {connection}{" "}
        {view.values.bond && <Value>bond {view.values.bond}</Value>}{" "}
        {view.values.rssi && <Value>rssi {view.values.rssi}</Value>}{" "}
        {view.values.mtu && <Value>{view.values.mtu}</Value>}{" "}
        {view.values.phy && <Value>{view.values.phy}</Value>}
      </Text>
      <HStack gap={2} wrap="wrap">
        <Button
          size="sm"
          variant="secondary"
          label="Discover GATT"
          onClick={() => send({ type: "discoverGatt", connection })}
        />
        <Button
          size="sm"
          variant="secondary"
          label="Refresh GATT"
          onClick={() => send({ type: "refreshGattCache", connection })}
        />
        <Button
          size="sm"
          variant="secondary"
          label="Read RSSI"
          onClick={() => send({ type: "readRssi", connection })}
        />
        <Button
          size="sm"
          variant="secondary"
          label="Query MTU"
          onClick={() => send({ type: "queryMtu", connection })}
        />
        <Button
          size="sm"
          variant="secondary"
          label="Request MTU 185"
          onClick={() => send({ type: "requestMtu", connection, mtu: 185 })}
        />
        <Button
          size="sm"
          variant="secondary"
          label="Query PHY"
          onClick={() => send({ type: "queryPhy", connection })}
        />
        <Button
          size="sm"
          variant="secondary"
          label="Request PHY 2M"
          onClick={() =>
            send({
              type: "requestPhy",
              connection,
              preference: {
                tx: { le1m: false, le2m: true, leCoded: false },
                rx: { le1m: false, le2m: true, leCoded: false },
                codedOption: "noPreferred",
              },
            })
          }
        />
        <Button
          size="sm"
          variant="secondary"
          label="High priority"
          onClick={() => send({ type: "setConnectionPriority", connection, priority: "high" })}
        />
        <Button
          size="sm"
          variant="secondary"
          label="Bond"
          onClick={() => send({ type: "createBond", connection, pin: null })}
        />
        <Button
          size="sm"
          variant="secondary"
          label="Remove bond"
          onClick={() => send({ type: "removeBond", connection })}
        />
        <Button
          size="sm"
          variant="destructive"
          label="Disconnect"
          onClick={() => send({ type: "disconnect", connection })}
        />
      </HStack>

      {view.unverifiedSession && (
        <HStack gap={2} wrap="wrap">
          <Text color="secondary">GATT observation lost. Disable any subscriptions and rediscover.</Text>
          {Object.values(view.subscriptions).map((subscription) => (
            <Button
              key={subscription}
              size="sm"
              variant="secondary"
              label={`Unsubscribe ${subscription}`}
              onClick={() => send({ type: "unsubscribe", connection, session: view.unverifiedSession!, subscription })}
            />
          ))}
        </HStack>
      )}
      {!view.unverifiedSession && !view.discovered && view.gattSession !== null && Object.keys(view.subscriptions).length > 0 && (
        <HStack gap={2} wrap="wrap">
          <Text color="secondary">Reattached with active subscriptions. Discover GATT to list services or unsubscribe directly.</Text>
          {Object.values(view.subscriptions).map((subscription) => (
            <Button
              key={subscription}
              size="sm"
              variant="secondary"
              label={`Unsubscribe ${subscription}`}
              onClick={() => send({ type: "unsubscribe", connection, session: view.gattSession!, subscription })}
            />
          ))}
        </HStack>
      )}
      {view.services.length === 0 ? (
        <Text color="secondary">
          {!view.discovered ? "Discover GATT to list services." : "No services."}
        </Text>
      ) : (
        view.services.map((service) => (
          <ServiceView
            key={`${view.connection}:${view.gattSession ?? "none"}:${service.id}`}
            service={service}
            view={view}
            send={send}
          />
        ))
      )}
    </Section>
  );
}

function ServiceView(props: {
  service: GattService;
  view: ConnectionView;
  send: (request: ClientRequest) => void;
}) {
  const { service, view, send } = props;
  return (
    <VStack gap={1}>
      <Text type="code">
        service {service.uuid}
        {service.primary === false ? " (secondary)" : ""}
      </Text>
      {service.characteristics.map((characteristic) => (
        <CharacteristicView
          key={`${view.connection}:${view.gattSession ?? "none"}:${characteristic.id}`}
          characteristic={characteristic}
          view={view}
          send={send}
        />
      ))}
    </VStack>
  );
}

function CharacteristicView(props: {
  characteristic: GattCharacteristic;
  view: ConnectionView;
  send: (request: ClientRequest) => void;
}) {
  const { characteristic, view, send } = props;
  const connection = view.connection;
  const session = view.gattSession;
  const [text, setText] = useState("");
  const [hex, setHex] = useState(false);
  const { properties } = characteristic;
  // The plugin takes the mode as data; a characteristic that supports both must let the caller
  // choose. A single-capability characteristic is not ambiguous and needs no control.
  const [mode, setMode] = useState<"notification" | "indication">(
    properties.notifiable ? "notification" : "indication",
  );
  const subscription = ownGet(view.subscriptions, characteristic.id);
  const value = ownGet(view.values, `c${characteristic.id}`);
  const hexBytes = hex ? parseHexBytes(text) : null;
  const writeValue = hex
    ? hexBytes === null
      ? null
      : bytesToBase64(hexBytes)
    : encodeText(text);

  if (session === null) {
    return null;
  }

  const propertiesText = [
    properties.readable ? "read" : null,
    properties.writableWithResponse ? "write" : null,
    properties.writableWithoutResponse ? "write-no-response" : null,
    properties.notifiable ? "notify" : null,
    properties.indicatable ? "indicate" : null,
  ]
    .filter(Boolean)
    .join(" ");

  return (
    <VStack gap={1} data-testid="characteristic">
      <Text type="code">
        char {characteristic.uuid}{" "}
        <Text color="secondary" type="code">
          {propertiesText}
        </Text>{" "}
        {value && <Value>{value}</Value>}
      </Text>
      <HStack gap={2} wrap="wrap" data-testid="characteristic-controls">
        {properties.readable && (
          <Button
            size="sm"
            variant="secondary"
            label="Read"
            onClick={() =>
              send({
                type: "readCharacteristic",
                connection,
                session,
                characteristic: characteristic.id,
              })
            }
          />
        )}
        {(properties.writableWithResponse || properties.writableWithoutResponse) && (
          <>
            <TextInput
              size="sm"
              width={192}
              label={`${hex ? "hex bytes" : "text"} to write to ${characteristic.uuid}`}
              isLabelHidden
              data-testid="characteristic-write"
              placeholder={hex ? "68 65 6c 6c 6f" : "text to write"}
              value={text}
              onChange={(next) => setText(next)}
            />
            <Button
              size="sm"
              variant={hex ? "primary" : "secondary"}
              label="Hex"
              data-testid="characteristic-write-mode"
              onClick={() => setHex((current) => !current)}
            />
            <Button
              size="sm"
              variant="secondary"
              label="Write"
              isDisabled={writeValue === null}
              onClick={() => {
                if (writeValue === null) {
                  return;
                }
                send({
                  type: "writeCharacteristic",
                  connection,
                  session,
                  characteristic: characteristic.id,
                  value: writeValue,
                  writeType: properties.writableWithResponse
                    ? "withResponse"
                    : "withoutResponse",
                });
              }}
            />
          </>
        )}
        {subscription ? (
          <Button
            size="sm"
            variant="secondary"
            label="Unsubscribe"
            onClick={() => send({ type: "unsubscribe", connection, session, subscription })}
          />
        ) : (
          (properties.notifiable || properties.indicatable) && (
            <>
              {properties.notifiable && properties.indicatable && (
                <Button
                  size="sm"
                  variant="secondary"
                  label={mode === "notification" ? "Notify" : "Indicate"}
                  data-testid="subscribe-mode"
                  onClick={() =>
                    setMode((current) =>
                      current === "notification" ? "indication" : "notification",
                    )
                  }
                />
              )}
              <Button
                size="sm"
                variant="secondary"
                label="Subscribe"
                onClick={() =>
                  send({
                    type: "subscribe",
                    connection,
                    session,
                    characteristic: characteristic.id,
                    mode,
                  })
                }
              />
            </>
          )
        )}
      </HStack>
      {characteristic.descriptors.map((descriptor) => (
        <DescriptorView
          key={`${view.connection}:${session}:${descriptor.id}`}
          descriptorId={descriptor.id}
          uuid={descriptor.uuid}
          characteristicId={characteristic.id}
          characteristicUuid={characteristic.uuid}
          view={view}
          session={session}
          send={send}
        />
      ))}
    </VStack>
  );
}

function DescriptorView(props: {
  descriptorId: string;
  uuid: string;
  characteristicId: string;
  characteristicUuid: string;
  view: ConnectionView;
  session: string;
  send: (request: ClientRequest) => void;
}) {
  const { descriptorId, uuid, characteristicId, characteristicUuid, view, session, send } = props;
  const connection = view.connection;
  const [text, setText] = useState("");
  const value = ownGet(view.values, `d${descriptorId}`);

  return (
    <HStack gap={2} wrap="wrap" align="center" data-testid="descriptor">
      <Text type="code" color="secondary">
        descriptor {uuid} of {characteristicUuid}
      </Text>
      <Button
        size="sm"
        variant="secondary"
        label="Read"
        onClick={() =>
          send({
            type: "readDescriptor",
            connection,
            session,
            characteristic: characteristicId,
            descriptor: descriptorId,
          })
        }
      />
      <TextInput
        size="sm"
        width={160}
        label={`text to write to descriptor ${uuid}`}
        isLabelHidden
        data-testid="descriptor-write"
        placeholder="text to write"
        value={text}
        onChange={(next) => setText(next)}
      />
      <Button
        size="sm"
        variant="secondary"
        label="Write"
        onClick={() =>
          send({
            type: "writeDescriptor",
            connection,
            session,
            characteristic: characteristicId,
            descriptor: descriptorId,
            value: encodeText(text),
          })
        }
      />
      {value && <Value>{value}</Value>}
    </HStack>
  );
}

function InventorySection(props: { state: DaemonState; send: (request: ClientRequest) => void }) {
  const { state, send } = props;
  const platformAdoption = describePlatformAdoption(state);
  return (
    <Section title="Inventory">
      <HStack gap={2} wrap="wrap">
        <Button
          size="sm"
          variant="secondary"
          label="Connected"
          onClick={() => send({ type: "queryDevices", kind: "connected", services: [] })}
        />
        <Button
          size="sm"
          variant="secondary"
          label="Bonded"
          onClick={() => send({ type: "queryDevices", kind: "bonded", services: [] })}
        />
        <Button
          size="sm"
          variant="secondary"
          label="Companion"
          onClick={() => send({ type: "queryDevices", kind: "companion", services: [] })}
        />
      </HStack>
      <VStack as="ul" gap={0} className="plain-list">
        {state.devices.length === 0 ? (
          <li>
            <Text color="secondary">
              {state.devicesKind ? `No ${state.devicesKind} devices.` : "No inventory yet."}
            </Text>
          </li>
        ) : (
          state.devices.map((device) => {
            // A platform identity is the only way back to a peer that is not in this session's
            // inventory yet, so it is offered only when the record actually reports one.
            const platformId = device.platformId;
            return (
              <li key={device.key} className="list-row" data-testid="device">
                <HStack gap={2} align="center" wrap="wrap">
                  <Text type="code">
                    {device.localName ?? "(unnamed)"} key={device.key}{" "}
                    {[device.connected ? "connected" : null, device.bonded ? "bonded" : null]
                      .filter(Boolean)
                      .join(" ")}
                  </Text>
                  <Button
                    size="sm"
                    variant="secondary"
                    label="Adopt"
                    onClick={() => send({ type: "adoptPeripheral", key: device.key })}
                  />
                  {platformId ? (
                    <Button
                      size="sm"
                      variant="secondary"
                      label="Adopt platform"
                      onClick={() =>
                        send({ type: "adoptPlatform", platformId: platformId })
                      }
                    />
                  ) : null}
                </HStack>
              </li>
            );
          })
        )}
      </VStack>
      {platformAdoption !== null && (
        <Text type="code" color="secondary" data-testid="platform-adopt">
          {platformAdoption}
        </Text>
      )}
    </Section>
  );
}

/**
 * The platform-adoption fact a scene can read, or `null` before the first one.
 *
 * `matches` is the page's own comparison: the inventory key that reported this identity against
 * the key the backend resolved. A miss is not a failed call — it is the fact that the platform
 * answered with a different peer — so it is rendered instead of assumed.
 */
function describePlatformAdoption(state: DaemonState): string | null {
  const adoption = state.platformAdopt;
  if (!adoption) {
    return null;
  }
  if (adoption.phase === "pending") {
    return `platform adoption pending ${adoption.platformId ?? "(unrequested)"}`;
  }
  if (adoption.phase === "failed") {
    return `platform adoption failed: ${adoption.detail ?? "no detail"}`;
  }
  const expected = state.devices.find(
    (device) => adoption.platformId !== null && device.platformId === adoption.platformId,
  )?.key;
  const matches =
    expected === undefined ? "unknown" : adoption.key === expected ? "yes" : "no";
  return `platform adoption answered key=${adoption.key ?? "none"} expected=${
    expected ?? "unknown"
  } matches=${matches}`;
}

function LogSection(props: { state: DaemonState }) {
  return (
    <Section title="Log">
      <ol className="log">
        {props.state.log.map((line, index) => (
          <li key={`${index}-${line.at}`} data-testid="log-line">
            {line.at} {line.text}
          </li>
        ))}
      </ol>
    </Section>
  );
}
