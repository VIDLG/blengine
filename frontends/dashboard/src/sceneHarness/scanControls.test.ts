import { describe, expect, it } from "vitest";
import {
  emptyScanView,
  initialLinkActivity,
  initialScanActivity,
  projectScanControls,
  withdrawnGattPatch,
} from "@blengine/scene-contract";

type Facts = Parameters<typeof projectScanControls>[0];

function controls(overrides: Partial<Facts> = {}) {
  return projectScanControls({
    view: { link: "connected" },
    run: initialScanActivity("adoption"),
    connection: initialLinkActivity(),
    controlsEnabled: true,
    currentRun: true,
    validTimeout: true,
    scanSubmitting: false,
    hasStop: false,
    hasPeripheral: true,
    hasConnectHandle: false,
    hasGatt: true,
    hasSubscription: true,
    gattReads: 0,
    properties: {
      readable: true, writableWithResponse: true, writableWithoutResponse: false,
      notifiable: false, indicatable: true,
    },
    descriptorPayloadReady: true,
    inventoryPending: false,
    adoptPending: false,
    ...overrides,
  });
}

describe("scene control projection", () => {
  it("requires a current connection, not just an old connected label or target", () => {
    for (const facts of [{ currentRun: false }, { controlsEnabled: false }, { connection: undefined }]) {
      expect(controls(facts)).toMatchObject({
        canDisconnect: false, canDiscoverGatt: false, canReadGatt: false, canWriteGatt: false,
        canReadDescriptor: false, canQueryDevices: false, canEnableNotifications: false,
        canPullNotification: false, canDisableNotifications: false,
      });
    }
    expect(controls()).toMatchObject({
      canReadGatt: true, canWriteGatt: true, canWriteNoResponse: false,
      canEnableNotifications: true, canPullNotification: true,
    });
  });

  it("allows cancellation without a wait budget but never fabricates a pending read", () => {
    const busy = { ...initialLinkActivity(), gattPending: true };
    const facts = { validTimeout: false, connection: busy, gattReads: 1 };
    expect(controls(facts)).toMatchObject({ canCancelGattRead: true, canReadGatt: false, canLinkFact: false });
    expect(controls({ ...facts, gattReads: 0 }).canCancelGattRead).toBe(false);
    expect(controls({ ...facts, connection: { ...busy, cancelReadPending: true } }).canCancelGattRead).toBe(false);
  });

  it("keeps a retained disable control on watch loss without allowing new pulls", () => {
    const view = { ...emptyScanView(), link: "connected" as const, descriptorValue: "0100" };
    const lost = { ...view, ...withdrawnGattPatch(false, true, "watch lost") };
    expect(lost).toMatchObject({ gattPhase: "failed", notifyPhase: "unverified", descriptorValue: undefined });
    const facts = { view: lost, hasGatt: false };
    expect(controls(facts)).toMatchObject({
      canReadGatt: false, canEnableNotifications: false, canPullNotification: false, canDisableNotifications: true,
    });
    expect(controls({ ...facts, connection: { ...initialLinkActivity(), notifyTerminal: true } })
      .canDisableNotifications).toBe(false);
    expect(withdrawnGattPatch(true, true)).toMatchObject({ gattPhase: "discovering", notifyPhase: "ended" });
    expect(view.descriptorValue).toBe("0100");
  });

  it("keeps owner-only inventory separate from scan submission and a terminal scan", () => {
    const view = { link: "none" as const, deviceKeys: ["peer"], devicePlatforms: { peer: "platform" } };
    const beforeScan = { view, connection: undefined, run: undefined, currentRun: false };
    expect(controls(beforeScan)).toMatchObject({
      canQueryDevices: false, canQueryInventory: true, canAdopt: true, canAdoptPlatform: true,
    });
    expect(controls({ ...beforeScan, scanSubmitting: true })).toMatchObject({
      canQueryInventory: false, canAdopt: false, canAdoptPlatform: false,
    });
    const stopped = { view, connection: undefined, run: { ...initialScanActivity("scan"), terminal: true } };
    expect(controls(stopped)).toMatchObject({ canPullScan: false, canConnect: true, canAutoConnect: true });
    expect(controls({ ...stopped, run: { ...stopped.run, autoPending: true } }).canConnect).toBe(false);
  });
});
