/**
 * The dashboard's rendering contract, with its state injected.
 *
 * This is the component-test layer the React Native consumer also has: render a canned state and
 * assert the pinned surface, without a socket, a webview or a BLE owner. The scene executor drives
 * the same surface in the real window; these tests catch a projection that renders the wrong fact.
 */
import { Theme } from "@astryxdesign/core/theme";
import { ActionButton, DeviceList, GattDetails, ScanOverview } from "@blengine/workbench-ui";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { Workbench } from "./App";
import { defaultThemeSlug, themes } from "./astryx-themes";
import { initialState, type DaemonState } from "./useDaemon";

function state(overrides: Partial<DaemonState> = {}): DaemonState {
  return { ...initialState(), ...overrides };
}

function render(view: DaemonState): string {
  return renderToStaticMarkup(
    <Theme theme={themes[defaultThemeSlug]}>
      <Workbench token="token" state={view} send={() => {}} select={() => {}} />
    </Theme>,
  );
}

const HOST = { client: "c1", backend: "fake", platform: "test", contract: 1 };
const ADAPTER = {
  state: "poweredOn",
  scanAuth: "authorized",
  linkAuth: "authorized",
  name: "Fake Adapter",
};

describe("the dashboard surface", () => {
  it("renders the phase, host and adapter facts it was given", () => {
    const html = render(state({ phase: "connected", host: HOST, adapter: ADAPTER }));
    expect(html).toContain('data-testid="phase"');
    expect(html).toContain('data-testid="host-backend"');
    expect(html).toContain('data-testid="host-platform"');
    expect(html).toContain(">test<");
    expect(html).toContain('data-testid="adapter-state"');
    expect(html).toContain(">poweredOn<");
    expect(html).toContain('data-testid="adapter-name"');
    expect(html).toContain("Fake Adapter");
  });

  it("renders one advertisement row with its name and a Connect control", () => {
    const html = render(
      state({
        phase: "connected",
        host: HOST,
        advertisements: [
          { peripheral: "1", name: "FakePeripheral", rssi: -40, services: [], count: 2 },
        ],
      }),
    );
    expect(html).toContain('data-testid="advertisement"');
    expect(html).toContain("FakePeripheral");
    expect(html).toContain("Connect");
  });

  it("keeps the scene note separate from the scan state and counts sightings per peer", () => {
    const html = render(state({
      phase: "connected",
      note: "scan finished",
      advertisements: [
        { peripheral: "1", name: null, rssi: 0, services: ["service"], count: 2 },
        { peripheral: "2", name: "other", rssi: null, services: [], count: 1 },
      ],
    }));
    expect(html).toMatch(/data-testid="scan-note"[^>]*>scan finished</);
    expect(html.match(/data-testid="advertisement"/g)).toHaveLength(2);
    expect(html).toContain("0 dBm (unnamed) [service] peripheral=1 ×2");
    expect(html).toContain("? other [] peripheral=2 ×1");
  });

  it("renders service controls only for their reported properties and keeps descriptor inputs", () => {
    const html = render(state({
      phase: "connected",
      activeConnection: "1",
      connections: {
        "1": {
          connection: "1", gattSession: "7", discovered: true, subscriptions: {}, values: {},
          services: [{
            id: "3", uuid: "service", primary: false,
            characteristics: [{
              id: "4", uuid: "char",
              properties: {
                readable: true, writableWithResponse: false, writableWithoutResponse: false,
                notifiable: true, indicatable: false,
              },
              descriptors: [{ id: "5", uuid: "descriptor" }],
            }],
          }],
        },
      },
    }));
    expect(html).toContain("service service (secondary)");
    expect(html).toContain('data-testid="characteristic-controls"');
    expect(html).toContain('aria-label="Read"');
    expect(html).toContain('aria-label="Subscribe"');
    expect(html).not.toContain('data-testid="characteristic-write"');
    expect(html).not.toContain('data-testid="subscribe-mode"');
    expect(html).toContain('data-testid="descriptor-write"');
  });

  it("renders real RSD controls with classes, not inline styles or a second connect path", () => {
    const html = renderToStaticMarkup(
      <>
        <ScanOverview phase={{ value: "running" }} resultCount={2} />
        <DeviceList samples={["first", "second"]} />
        <GattDetails rows={["one", "two"]} value="value">
          <ActionButton title="Read" disabled onPress={() => {}} />
        </GattDetails>
      </>,
    );
    expect(html).toContain("first\n\nsecond");
    expect(html).toContain("one\ntwo");
    expect(html).not.toContain("Connect");
    expect(html).toMatch(/<button[^>]+disabled=""[^>]*>Read<\/button>/);
    expect(html).toMatch(/<button[^>]+class="[^"]+"/);
    expect(html).not.toMatch(/<style\b|\sstyle=/i);
  });

  it("renders the auto-connect control the scene lane taps", () => {
    expect(render(state())).toContain('data-testid="auto-connect"');
  });

  it("renders a pending connect with Cancel instead of an empty connection", () => {
    const html = render(state({
      phase: "connected",
      host: HOST,
      pending: [{ requestId: "a", peripheral: "1" }, { requestId: "b", peripheral: "2" }],
    }));
    expect(html.match(/data-testid="pending-operation"/g)).toHaveLength(2);
    expect(html).toContain('data-testid="pending-operation"');
    expect(html).toContain("Cancel");
  });

  it("renders Cancel for a pending connect even when another connection is already open", () => {
    const html = render(
      state({
        phase: "connected",
        host: HOST,
        pending: [{ requestId: "a", peripheral: "1" }],
        connections: {
          "2": {
            connection: "2",
            discovered: false,
            gattSession: null,
            services: [],
            subscriptions: {},
            values: {},
          },
        },
        activeConnection: "2",
      }),
    );
    expect(html).toContain('data-testid="connection"');
    expect(html).toContain('data-testid="pending-operation"');
    expect(html).toContain("Cancel");
  });

  it("renders one link without tabs and two links with a tab each", () => {
    const link = (id: string) => ({
      connection: id,
      discovered: false,
      gattSession: null,
      services: [],
      subscriptions: {},
      values: {},
    });
    const one = render(
      state({
        phase: "connected",
        host: HOST,
        connections: { "2": link("2") },
        activeConnection: "2",
      }),
    );
    expect(one).toContain('data-testid="connection"');
    expect(one).toContain("connection 2");
    expect(one).not.toContain('data-testid="connection-tabs"');

    const two = render(
      state({
        phase: "connected",
        host: HOST,
        connections: { "2": link("2"), "3": link("3") },
        activeConnection: "3",
      }),
    );
    expect(two).toContain('data-testid="connection-tabs"');
    expect(two.match(/data-testid="connection-tab"/g)).toHaveLength(2);
  });

  it("renders an inventory answer or its empty note", () => {
    const empty = render(state({ phase: "connected", host: HOST, devicesKind: "bonded" }));
    expect(empty).toContain("No bonded devices.");

    const filled = render(
      state({
        phase: "connected",
        host: HOST,
        devicesKind: "connected",
        devices: [
          {
            key: "1",
            platformId: null,
            localName: "FakePeripheral",
            connected: true,
            bonded: false,
          },
        ],
      }),
    );
    expect(filled).toContain('data-testid="device"');
    expect(filled).toContain("FakePeripheral");
    expect(filled).toContain("connected");
  });

  it("offers a platform adoption only for a record that reports an identity", () => {
    const record = {
      key: "1",
      localName: "FakePeripheral",
      connected: true,
      bonded: false,
    };
    const keyOnly = render(
      state({
        phase: "connected",
        host: HOST,
        devicesKind: "connected",
        devices: [{ ...record, platformId: null }],
      }),
    );
    expect(keyOnly).toContain("Adopt");
    expect(keyOnly).not.toContain("Adopt platform");

    const withPlatform = render(
      state({
        phase: "connected",
        host: HOST,
        devicesKind: "connected",
        devices: [{ ...record, platformId: "fake-platform-peer" }],
      }),
    );
    expect(withPlatform).toContain("Adopt platform");
  });

  it("renders the platform adoption fact a scene reads", () => {
    const answered = render(
      state({
        phase: "connected",
        host: HOST,
        devicesKind: "connected",
        devices: [
          {
            key: "1",
            platformId: "fake-platform-peer",
            localName: "FakePeripheral",
            connected: true,
            bonded: false,
          },
        ],
        platformAdopt: {
          platformId: "fake-platform-peer",
          phase: "answered",
          key: "1",
          detail: null,
        },
      }),
    );
    expect(answered).toContain('data-testid="platform-adopt"');
    // The page's own comparison: the identity it asked about belongs to key 1.
    expect(answered).toContain("matches=yes");

    const failed = render(
      state({
        phase: "connected",
        host: HOST,
        platformAdopt: {
          platformId: "AA:BB:CC",
          phase: "failed",
          key: null,
          detail: "the platform never allocated this identity",
        },
      }),
    );
    expect(failed).toContain("platform adoption failed");
    expect(failed).toContain("never allocated");
  });

  it("renders the log lines a scene reads", () => {
    const html = render(
      state({
        phase: "connected",
        host: HOST,
        log: [{ at: "12:00:00", text: "scan started: session 1" }],
      }),
    );
    expect(html).toContain('data-testid="log-line"');
    expect(html).toContain("scan started: session 1");
  });

  it("shows Discover GATT prompt and Unsubscribe controls on reattached connections with surviving subscriptions", () => {
    const html = render(
      state({
        phase: "connected",
        host: HOST,
        activeConnection: "7",
        connections: {
          "7": {
            connection: "7",
            discovered: false,
            gattSession: "12",
            services: [],
            subscriptions: { "3": "44" },
            values: {},
          },
        },
      }),
    );
    expect(html).toContain("Discover GATT to list services.");
    expect(html).not.toContain("No services.");
    expect(html).toContain("Unsubscribe 44");
  });
});
