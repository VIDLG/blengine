import { useEffect, useState, useSyncExternalStore } from "react";
import { Ids, WORKBENCH_PAGES } from "@blengine/scene-contract";
import {
  ActionLedger,
  CommandOutcome,
  CommandStrip,
  DeviceList,
  GattDetails,
  NotificationHistory,
  ScanOverview,
  ScanStatus,
  SessionEvidence,
  SessionHeader,
  SessionSnapshot,
} from "@blengine/workbench-ui";
import {
  SceneHarnessController,
  type SceneHarnessSnapshot,
} from "./controller";
import type { TauriBlengClient } from "./client";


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


function RunDetails({ snap }: { snap: SceneHarnessSnapshot }) {
  const { view } = snap;
  const { gatt } = view;
  return (
    <>
      <ScanOverview
        phase={{ value: view.phase, id: Ids.scan.state }}
        resultCount={view.samples.length}
        link={{ value: view.link, id: Ids.link.state }}
        gatt={{ value: view.gattPhase, id: Ids.gatt.state }}
        notifications={{ value: view.notifyPhase, id: Ids.notify.state }}
      />
      <ScanStatus data-testid={Ids.scan.filter}>{snap.filterSummary}</ScanStatus>
      {view.error && <ScanStatus data-testid={Ids.scan.error} error>{view.error}</ScanStatus>}
      <DeviceList data-testid={Ids.scan.samples} samples={view.samples} />
      <GattDetails
        data-testid={Ids.gatt.panel}
        summaryId={Ids.gatt.summary}
        topology={gatt ? {
          services: gatt.services.length, characteristics: gatt.characteristics, omitted: gatt.omitted,
        } : null}
        rowsId={Ids.gatt.rows}
        rows={gatt?.addressable.map((entry) => `${entry.key} ${snap.gattCharacteristicText(entry)}`) ?? []}
      />
      <NotificationHistory
        ids={Ids.notify}
        mode={view.notifyMode}
        total={view.notifyTotal}
        samples={view.notifySamples}
        error={view.notifyError}
      />
    </>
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

        <SessionHeader
          ids={Ids}
          pages={WORKBENCH_PAGES}
          page={snap.page}
          state={snap.state}
          error={snap.error}
          runStatus={snap.runStatus}
          scanLatest={snap.view.total > 0 ? snap.view.samples.at(-1) : undefined}
          notifyLatest={snap.view.notifyTotal > 0 ? snap.view.notifySamples.at(-1) : undefined}
          canStart={snap.canStartSession}
          canClose={snap.canCloseSession}
          onNavigate={(title) => controller.setPage(title)}
          onStart={() => void controller.startSession()}
          onClose={() => void controller.closeSession()}
        />

        {snap.ownerRetired && (
          <ScanStatus live>
            Manual Start is unavailable after shutdown. Restart the Tauri app for a new manual session.
          </ScanStatus>
        )}

        {snap.page === "Current run" && snap.snapshot ? (
          <SessionSnapshot ids={Ids.snapshot} snapshot={snap.snapshot} />
        ) : null}

        {snap.page === "Evidence" && snap.evidence?.snapshot ? (
          <SessionSnapshot ids={Ids.snapshot} snapshot={snap.evidence.snapshot} prefix="evidence-" />
        ) : null}

        {snap.page === "Current run" ? (
          <div className="harness-console" data-testid={Ids.command.console}>
            <CommandStrip
              strip="scan"
              data-testid={Ids.scan.primaryControls}
              controls={Ids.controls}
              actions={{
                startScan: [snap.canStartScan, () => void controller.startScan()],
                nextScanEvent: [snap.canPullScan, () => void controller.pullScan()],
                stopScan: [snap.canStopScan, () => void controller.stopScan(), snap.stopTitle],
                devicesQuery: [snap.canQueryDevices, () => void controller.queryDevices("connected")],
              }}
            />

            <CommandStrip
              strip="link"
              data-testid={Ids.link.controls}
              controls={Ids.controls}
              actions={{
                connectPeripheral: [snap.canConnect, () => void controller.connect()],
                cancelConnect: [snap.canCancelConnect, () => void controller.cancelConnect()],
                disconnectPeripheral: [snap.canDisconnect, () => void controller.disconnect()],
                discoverGatt: [snap.canDiscoverGatt, () => void controller.discoverGatt()],
                readRssi: [snap.canReadRssi, () => void controller.readRssi()],
                mtuQuery: [snap.canLinkFact, () => void controller.queryMtu()],
                mtuRequest: [snap.canLinkFact, () => void controller.requestMtu()],
                phyQuery: [snap.canLinkFact, () => void controller.queryPhy()],
                phyRequest: [snap.canLinkFact, () => void controller.requestPhy()],
                priorityHigh: [snap.canLinkFact, () => void controller.requestHighPriority()],
                refreshGatt: [snap.canLinkFact, () => void controller.refreshGattCache()],
              }}
            />

            <CommandInput
              id={Ids.controls.gattTarget}
              label="characteristic UUID"
              value={snap.gattTarget}
              onChange={controller.setGattTarget}
            />

            <CommandStrip
              strip="gatt"
              data-testid={Ids.gatt.actionStrip}
              controls={Ids.controls}
              actions={{
                gattRead: [snap.canReadGatt, () => void controller.readGatt()],
                gattWrite: [snap.canWriteGatt, () => void controller.writeGatt()],
                gattWriteNoResponse: [snap.canWriteNoResponse, () => void controller.writeGattNoResponse()],
                gattSubscribe: [snap.canEnableNotifications, () => void controller.enableNotifications()],
                cancelGattRead: [snap.canCancelGattRead, () => void controller.cancelRead()],
              }}
            />

            <CommandOutcome
              ids={Ids}
              rssi={snap.view.rssi === undefined ? "RSSI not read" : `${snap.view.rssi} dBm`}
              rssiError={snap.view.rssiError}
              gattError={snap.view.gattError}
              gattResult={snap.view.gattResult}
              gattCancel={snap.view.gattCancel}
            />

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

            <CommandStrip
              strip="notify"
              data-testid={Ids.notify.actionStrip}
              controls={Ids.controls}
              actions={{
                pullNotification: [snap.canPullNotification, () => void controller.pullNotification()],
                disableNotifications: [snap.canDisableNotifications, () => void controller.disableNotifications()],
                descriptorRead: [snap.canReadDescriptor, () => void controller.readDescriptor(), "Read CCCD"],
                descriptorWrite: [snap.canWriteDescriptor, () => void controller.writeDescriptor(), "Write CCCD"],
              }}
            />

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
            <CommandStrip
              strip="pairing"
              data-testid={Ids.probe.autoStrip}
              controls={Ids.controls}
              actions={{
                autoConnect: [snap.canAutoConnect, () => void controller.autoConnect()],
                createBond: [snap.canCreateBond, () => void controller.createBond()],
                removeBond: [snap.canRemoveBond, () => void controller.removeBond()],
              }}
            />
            <CommandStrip
              strip="inventory"
              data-testid={Ids.probe.inventoryStrip}
              controls={Ids.controls}
              actions={{
                devicesBonded: [snap.canQueryInventory, () => void controller.queryDevices("bonded")],
                devicesCompanion: [snap.canQueryInventory, () => void controller.queryDevices("companion")],
                adoptPeripheral: [snap.canAdopt, () => void controller.adoptPeripheral()],
                adoptPlatform: [snap.canAdoptPlatform, () => void controller.adoptPlatform()],
              }}
            />
          </div>
        ) : null}

        <ActionLedger id={Ids.workbench.actionLedger} text={snap.actionLedger} />
      </div>

      <div className="harness-content" data-testid={Ids.workbench.content}>
        {snap.page === "Current run" && <RunDetails snap={snap} />}
        {snap.page === "Evidence" && <SessionEvidence ids={Ids.workbench} evidence={snap.evidence} />}
      </div>
    </div>
  );
}
