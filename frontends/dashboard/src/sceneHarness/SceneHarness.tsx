import { useEffect, useState, useSyncExternalStore } from "react";
import { Ids, WORKBENCH_PAGES } from "@blengine/scene-contract";
import type { AdapterView } from "@blengine/tauri-bleng";
import {
  SceneHarnessController,
  type SceneHarnessSnapshot,
} from "./controller";
import type { TauriBlengClient } from "./client";

function CommandButton(props: {
  id: string;
  title: string;
  disabled?: boolean;
  onClick: () => void;
}) {
  return (
    <button
      type="button"
      className="harness-btn"
      data-testid={props.id}
      disabled={props.disabled === true}
      onClick={props.onClick}
    >
      {props.title}
    </button>
  );
}

function CommandInput(props: {
  id: string;
  label: string;
  value: string;
  onChange: (value: string) => void;
}) {
  return (
    <label className="harness-input-row">
      <span className="harness-input-label">{props.label}</span>
      <input
        type="text"
        className="harness-input"
        data-testid={props.id}
        aria-label={props.label}
        autoCapitalize="none"
        autoCorrect="off"
        value={props.value}
        onChange={(event) => props.onChange(event.target.value)}
      />
    </label>
  );
}

function SnapshotCard(props: { snapshot: AdapterView; prefix?: string }) {
  const prefix = props.prefix ?? "";
  return (
    <div className="harness-snapshot">
      <span className="harness-caption">INIT — NOT LIVE</span>
      <span data-testid={Ids.snapshot.adapterState(prefix)}>{props.snapshot.state}</span>
      <span data-testid={Ids.snapshot.scanAuthorization(prefix)}>
        {props.snapshot.scanAuthorization}
      </span>
      <span data-testid={Ids.snapshot.connectionAuthorization(prefix)}>
        {props.snapshot.connectionAuthorization}
      </span>
      <span data-testid={Ids.snapshot.adapterName(prefix)}>
        {props.snapshot.name ?? "not reported"}
      </span>
    </div>
  );
}

export function SceneHarness(props: { client?: TauriBlengClient }) {
  const [controller] = useState(() => new SceneHarnessController(props.client));
  useEffect(() => {
    controller.mount();
    return () => controller.dispose();
  }, [controller]);
  const snap = useSyncExternalStore(
    controller.subscribe,
    controller.getSnapshot,
    controller.getSnapshot,
  );
  return <SceneHarnessView controller={controller} snap={snap} />;
}

export function SceneHarnessView(props: {
  controller: SceneHarnessController;
  snap: SceneHarnessSnapshot;
}) {
  const { controller, snap } = props;
  return (
    <div className="harness-page">
      <div className="harness-pinned">
        <div className="harness-eyebrow" data-testid={Ids.workbench.title}>
          BLENGINE FORMAL TAURI CONSUMER
        </div>

        <nav className="harness-row">
          {WORKBENCH_PAGES.map(([identifier, title]) => (
            <button
              key={identifier}
              type="button"
              className="harness-btn"
              data-testid={Ids.nav.page(identifier)}
              aria-selected={snap.page === title}
              onClick={() => controller.setPage(title)}
            >
              {title}
            </button>
          ))}
        </nav>

        <div className="harness-status-line">
          <span className="harness-page-title" data-testid={Ids.workbench.page}>
            {snap.page}
          </span>
          <span className="harness-state" data-testid={Ids.workbench.state}>
            {snap.state}
          </span>
        </div>

        {snap.error ? (
          <div className="harness-error" data-testid={Ids.workbench.error}>
            {snap.error}
          </div>
        ) : null}

        {snap.state === "closedWithError" ? (
          <div className="harness-error" data-testid={Ids.workbench.retirementWarning}>
            Owner is closed, but cleanup failed. This is not resource-zero or a passed host gate.
            Only an explicit Start session creates another owner; no cleanup retry is implied.
          </div>
        ) : null}

        <div className="harness-projection" data-testid={Ids.workbench.runStatus}>
          {snap.runStatus}
        </div>

        {snap.view.total > 0 ? (
          <pre className="harness-projection" data-testid={Ids.workbench.scanLatest}>
            {snap.view.samples[snap.view.samples.length - 1]}
          </pre>
        ) : null}

        {snap.view.notifyTotal > 0 ? (
          <div className="harness-projection" data-testid={Ids.workbench.notifyLatest}>
            {snap.view.notifySamples[snap.view.notifySamples.length - 1]}
          </div>
        ) : null}

        <div className="harness-row" data-testid={Ids.workbench.sessionControls}>
          <CommandButton
            id={Ids.workbench.startSession}
            title="Start session"
            disabled={!snap.canStartSession}
            onClick={() => {
              void controller.startSession();
            }}
          />
          <CommandButton
            id={Ids.workbench.closeSession}
            title="Close session"
            disabled={!snap.canCloseSession}
            onClick={() => {
              void controller.closeSession();
            }}
          />
        </div>

        {snap.page === "Current run" && snap.snapshot ? (
          <SnapshotCard snapshot={snap.snapshot} />
        ) : null}

        {snap.page === "Evidence" && snap.evidence?.snapshot ? (
          <SnapshotCard snapshot={snap.evidence.snapshot} prefix="evidence-" />
        ) : null}

        {snap.page === "Current run" ? (
          <div className="harness-console" data-testid={Ids.command.console}>
            <div className="harness-row" data-testid={Ids.scan.primaryControls}>
              <CommandButton
                id={Ids.controls.startScan}
                title="Start scan"
                disabled={!snap.canStartScan}
                onClick={() => {
                  void controller.startScan();
                }}
              />
              <CommandButton
                id={Ids.controls.nextScanEvent}
                title="Pull next"
                disabled={!snap.canPullScan}
                onClick={() => {
                  void controller.pullScan();
                }}
              />
              <CommandButton
                id={Ids.controls.stopScan}
                title={snap.stopTitle}
                disabled={!snap.canStopScan}
                onClick={() => {
                  void controller.stopScan();
                }}
              />
              <CommandButton
                id={Ids.controls.devicesQuery}
                title="Devices"
                disabled={!snap.canQueryDevices}
                onClick={() => {
                  void controller.queryDevices("connected");
                }}
              />
            </div>

            <div className="harness-row" data-testid={Ids.link.controls}>
              <CommandButton
                id={Ids.controls.connectPeripheral}
                title="Connect"
                disabled={!snap.canConnect}
                onClick={() => {
                  void controller.connect();
                }}
              />
              <CommandButton
                id={Ids.controls.cancelConnect}
                title="Cancel connect"
                disabled={!snap.canCancelConnect}
                onClick={() => {
                  void controller.cancelConnect();
                }}
              />
              <CommandButton
                id={Ids.controls.disconnectPeripheral}
                title="Disconnect"
                disabled={!snap.canDisconnect}
                onClick={() => {
                  void controller.disconnect();
                }}
              />
              <CommandButton
                id={Ids.controls.discoverGatt}
                title="Discover"
                disabled={!snap.canDiscoverGatt}
                onClick={() => {
                  void controller.discoverGatt();
                }}
              />
              <CommandButton
                id={Ids.controls.readRssi}
                title="RSSI"
                disabled={!snap.canReadRssi}
                onClick={() => {
                  void controller.readRssi();
                }}
              />
              <CommandButton
                id={Ids.controls.mtuQuery}
                title="MTU"
                disabled={!snap.canLinkFact}
                onClick={() => {
                  void controller.queryMtu();
                }}
              />
              <CommandButton
                id={Ids.controls.mtuRequest}
                title="MTU req"
                disabled={!snap.canLinkFact}
                onClick={() => {
                  void controller.requestMtu();
                }}
              />
              <CommandButton
                id={Ids.controls.phyQuery}
                title="PHY"
                disabled={!snap.canLinkFact}
                onClick={() => {
                  void controller.queryPhy();
                }}
              />
              <CommandButton
                id={Ids.controls.phyRequest}
                title="PHY 2M"
                disabled={!snap.canLinkFact}
                onClick={() => {
                  void controller.requestPhy();
                }}
              />
              <CommandButton
                id={Ids.controls.priorityHigh}
                title="Priority"
                disabled={!snap.canLinkFact}
                onClick={() => {
                  void controller.requestHighPriority();
                }}
              />
              <CommandButton
                id={Ids.controls.refreshGatt}
                title="Refresh"
                disabled={!snap.canLinkFact}
                onClick={() => {
                  void controller.refreshGattCache();
                }}
              />
            </div>

            <CommandInput
              id={Ids.controls.gattTarget}
              label="characteristic UUID"
              value={snap.gattTarget}
              onChange={controller.setGattTarget}
            />

            <div className="harness-row" data-testid={Ids.gatt.actionStrip}>
              <CommandButton
                id={Ids.controls.gattRead}
                title="Read"
                disabled={!snap.canReadGatt}
                onClick={() => {
                  void controller.readGatt();
                }}
              />
              <CommandButton
                id={Ids.controls.gattWrite}
                title="Write"
                disabled={!snap.canWriteGatt}
                onClick={() => {
                  void controller.writeGatt();
                }}
              />
              <CommandButton
                id={Ids.controls.gattWriteNoResponse}
                title="Write NR"
                disabled={!snap.canWriteNoResponse}
                onClick={() => {
                  void controller.writeGattNoResponse();
                }}
              />
              <CommandButton
                id={Ids.controls.gattSubscribe}
                title="Subscribe"
                disabled={!snap.canEnableNotifications}
                onClick={() => {
                  void controller.enableNotifications();
                }}
              />
              <CommandButton
                id={Ids.controls.cancelGattRead}
                title="Cancel read"
                disabled={!snap.canCancelGattRead}
                onClick={() => {
                  void controller.cancelRead();
                }}
              />
            </div>

            <div className="harness-outcome" data-testid={Ids.command.outcome}>
              <div data-testid={Ids.rssi.value}>
                {snap.view.rssi === undefined ? "RSSI not read" : `${snap.view.rssi} dBm`}
              </div>
              {snap.view.rssiError ? (
                <div className="harness-error" data-testid={Ids.rssi.error}>
                  {snap.view.rssiError}
                </div>
              ) : null}
              {snap.view.gattError ? (
                <div className="harness-error" data-testid={Ids.gatt.error}>
                  {snap.view.gattError}
                </div>
              ) : null}
              {snap.view.gattResult ? (
                <div data-testid={Ids.gatt.result}>{snap.view.gattResult}</div>
              ) : null}
              {snap.view.gattCancel ? (
                <div data-testid={Ids.gatt.cancel}>{snap.view.gattCancel}</div>
              ) : null}
            </div>

            <CommandInput
              id={Ids.controls.gattWriteValue}
              label="write payload"
              value={snap.writeText}
              onChange={controller.setWriteText}
            />
            <CommandInput
              id={Ids.controls.descriptorTarget}
              label="descriptor UUID"
              value={snap.descriptorTarget}
              onChange={controller.setDescriptorTarget}
            />

            <div className="harness-row" data-testid={Ids.notify.actionStrip}>
              <CommandButton
                id={Ids.controls.pullNotification}
                title="Pull value"
                disabled={!snap.canPullNotification}
                onClick={() => {
                  void controller.pullNotification();
                }}
              />
              <CommandButton
                id={Ids.controls.disableNotifications}
                title="Disable"
                disabled={!snap.canDisableNotifications}
                onClick={() => {
                  void controller.disableNotifications();
                }}
              />
              <CommandButton
                id={Ids.controls.descriptorRead}
                title="Read CCCD"
                disabled={!snap.canReadDescriptor}
                onClick={() => {
                  void controller.readDescriptor();
                }}
              />
              <CommandButton
                id={Ids.controls.descriptorWrite}
                title="Write CCCD"
                disabled={!snap.canWriteDescriptor}
                onClick={() => {
                  void controller.writeDescriptor();
                }}
              />
            </div>

            <CommandInput
              id={Ids.controls.scanObservationTimeout}
              label="timeout ms"
              value={snap.timeoutText}
              onChange={controller.setTimeoutText}
            />
            <CommandInput
              id={Ids.controls.scanServiceFilter}
              label="service filter"
              value={snap.filterText}
              onChange={controller.setFilterText}
            />
          </div>
        ) : null}

        {snap.page === "Probe" ? (
          <div className="harness-console" data-testid={Ids.probe.console}>
            <div className="harness-row" data-testid={Ids.probe.autoStrip}>
              <CommandButton
                id={Ids.controls.autoConnect}
                title="Auto-connect"
                disabled={!snap.canAutoConnect}
                onClick={() => {
                  void controller.autoConnect();
                }}
              />
              <CommandButton
                id={Ids.controls.createBond}
                title="Create bond"
                disabled={!snap.canCreateBond}
                onClick={() => {
                  void controller.createBond();
                }}
              />
              <CommandButton
                id={Ids.controls.removeBond}
                title="Remove bond"
                disabled={!snap.canRemoveBond}
                onClick={() => {
                  void controller.removeBond();
                }}
              />
            </div>
            <div className="harness-row" data-testid={Ids.probe.inventoryStrip}>
              <CommandButton
                id={Ids.controls.devicesBonded}
                title="Bonded inventory"
                disabled={!snap.canQueryInventory}
                onClick={() => {
                  void controller.queryDevices("bonded");
                }}
              />
              <CommandButton
                id={Ids.controls.devicesCompanion}
                title="Companion inventory"
                disabled={!snap.canQueryInventory}
                onClick={() => {
                  void controller.queryDevices("companion");
                }}
              />
              <CommandButton
                id={Ids.controls.adoptPeripheral}
                title="Adopt"
                disabled={!snap.canAdopt}
                onClick={() => {
                  void controller.adoptPeripheral();
                }}
              />
              <CommandButton
                id={Ids.controls.adoptPlatform}
                title="Adopt platform"
                disabled={!snap.canAdoptPlatform}
                onClick={() => {
                  void controller.adoptPlatform();
                }}
              />
            </div>
          </div>
        ) : null}

        <pre className="harness-ledger" data-testid={Ids.workbench.actionLedger}>
          {snap.actionLedger}
        </pre>
      </div>

      <div className="harness-content" data-testid={Ids.workbench.content}>
        {snap.page === "Evidence" ? (
          snap.evidence ? (
            <>
              <div data-testid={Ids.workbench.evidenceRun}>Run {snap.evidence.run}</div>
              {snap.evidence.omitted > 0 ? (
                <div data-testid={Ids.workbench.evidenceOmitted}>
                  {snap.evidence.omitted} earlier observations omitted from this bounded summary.
                </div>
              ) : null}
              <pre data-testid={Ids.workbench.lifecycleEvidence}>
                {snap.evidence.entries
                  .map(
                    (entry) =>
                      `${entry.sequence}. ${entry.action}: ${entry.result}${
                        entry.error === undefined ? "" : ` — ${entry.error}`
                      }`,
                  )
                  .join("\n")}
              </pre>
            </>
          ) : (
            <div data-testid={Ids.workbench.lifecycleEvidence}>No run has been requested.</div>
          )
        ) : null}
      </div>
    </div>
  );
}
