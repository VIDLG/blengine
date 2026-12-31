import React from 'react'
import { Ids } from './ids'
import { ScrollView, StyleSheet } from 'react-native'
import {
  ActionButton, ActionRow, DeviceList, GattDetails, InfoPanel, NotificationHistory,
  ScanOverview, ScanStatus, WorkbenchNote,
} from '@blengine/workbench-ui'
import type { useManualScan } from './useManualScan'
import { gattCharacteristicText } from './gattProjection'

type Controller = ReturnType<typeof useManualScan>

/**
 * Everything below is *content*: narration, the topology index, sample lists and history.
 * A human reads it; a UI scene never needs to reach it, because every command and every
 * polled value lives in the pinned console and the pinned status projection.
 *
 * This split is the design, not a preference. Android omits off-viewport `ScrollView`
 * children from the accessibility tree, so anything a scene must touch would have to be
 * scrolled to — and a gesture is only as accurate as the automation server's injection.
 * Content is allowed to be arbitrarily long precisely because nothing machine-relevant
 * lives in it.
 */

export function ScanConfiguration({ scan }: { scan: Controller }): React.JSX.Element {
  return (
    <InfoPanel data-testid={Ids.scan.configuration}>
      <ScanStatus data-testid={Ids.scan.filter}>{scan.filterSummary}</ScanStatus>
      {scan.filterError ? <ScanStatus data-testid={Ids.scan.filterError} error>{scan.filterError}</ScanStatus> : null}
      <WorkbenchNote size="detail">
        Manual scan — UI observations, not unique devices or an RF verdict. Bounded delivery:
        an unfiltered scan in a dense environment fails closed instead of dropping
        advertisements. The scan request is the filter above; the inputs are pinned with the
        commands.
      </WorkbenchNote>
    </InfoPanel>
  )
}

/** The run's phases and bounded counts, as a human reads them. Evidence shows this too. */
export function ScanSummary({ scan }: { scan: Controller }): React.JSX.Element {
  const { view } = scan
  return (
    <InfoPanel data-testid={Ids.scan.summary}>
      <ScanOverview
        phase={{ value: view.phase, id: Ids.scan.state }}
        resultCount={view.samples.length}
        link={{ value: view.link, id: Ids.link.state }}
        gatt={{ value: view.gattPhase, id: Ids.gatt.state }}
        notifications={{ value: view.notifyPhase, id: Ids.notify.state }}
      />
      <ScanStatus data-testid={Ids.scan.count}>{`${view.total} advertisements observed; ${Math.max(0, view.total - view.samples.length)} samples omitted (latest 8 only).`}</ScanStatus>
      {view.accepted ? <ScanStatus data-testid={Ids.scan.accepted}>Submission accepted; only the original start wait observes startup.</ScanStatus> : null}
      {view.error ? <ScanStatus data-testid={Ids.scan.error} error>{view.error}</ScanStatus> : null}
      {view.ended ? <ScanStatus data-testid={Ids.scan.ended}>{`ended: ${view.ended}`}</ScanStatus> : null}
      <ScanStatus data-testid={Ids.scan.resource}>{view.retained
        ? 'Scan/control retained; native stop/resource-zero is not proven by an observation failure.'
        : 'No scan retained for active controls; not proof of owner resource-zero.'}</ScanStatus>
      <ScrollView testID={Ids.scan.sampleViewport} nestedScrollEnabled style={styles.sampleViewport}>
        <DeviceList data-testid={Ids.scan.samples} samples={view.samples} />
      </ScrollView>
    </InfoPanel>
  )
}

/** The peer's discovered topology, as a human reads it: full rows, properties, descriptors. */
export function GattPanel({ scan }: { scan: Controller }): React.JSX.Element {
  const { gatt } = scan.view
  return (
    <GattDetails
      data-testid={Ids.gatt.panel}
      summaryId={Ids.gatt.summary}
      topology={gatt ? {
        services: gatt.services.length, characteristics: gatt.characteristics, omitted: gatt.omitted,
      } : null}
      rowsId={Ids.gatt.rows}
      rows={gatt?.addressable.map(entry => `${entry.key} ${gattCharacteristicText(entry)}`) ?? []}
    >
      <ScanStatus data-testid={Ids.gatt.targetStatus}>{resolveText(scan)}</ScanStatus>
      {/* The outcome of a read, write or RSSI request is pinned in the command console:
          it must be observable without scrolling, so it is never rendered here. */}
      <WorkbenchNote size="detail">
        Rows are keyed by discovery position for reading only. The action strip targets the
        characteristic UUID you declare in the console, so acting never depends on a position.
      </WorkbenchNote>
    </GattDetails>
  )
}

function resolveText(scan: Controller): string {
  const declared = scan.gattTarget.trim()
  if (declared === '') return 'No characteristic declared'
  if (scan.gattTargetStatus === 'invalid') return `Not a full 128-bit UUID: ${declared.slice(0, 40)}`
  if (scan.gattTargetStatus === 'none') return `No discovered characteristic matches ${declared}`
  if (scan.gattTargetStatus === 'ambiguous') {
    return `${scan.gattTargetMatches} characteristics share ${declared}; refusing to guess`
  }
  return `${declared} [${scan.gattTargetProperties}]`
}

/** The subscription stream, as a human reads it; the commands and their outcome are pinned. */
export function NotifyPanel({ scan }: { scan: Controller }): React.JSX.Element {
  const { view } = scan
  return (
    <NotificationHistory
      ids={{
        panel: Ids.notify.panel, mode: Ids.notify.mode, count: Ids.notify.count,
        samples: Ids.notify.samples, error: Ids.notify.error,
      }}
      mode={view.notifyMode}
      total={view.notifyTotal}
      samples={view.notifySamples}
      error={view.notifyError}
    >
      <WorkbenchNote size="detail">
        A subscription is a stream: a value backlog that overflows fails closed instead of
        dropping values. An observation timeout is not a stopped subscription.
      </WorkbenchNote>
    </NotificationHistory>
  )
}

/** The run's narration and its retire-cancel controls, which stay human-only. */
export function ManualScanDetails({ scan }: { scan: Controller }): React.JSX.Element {
  return (
    <InfoPanel>
      <ScanStatus data-testid={Ids.link.detail}>{scan.view.link === 'connected'
        ? 'Connection retained; native teardown is only proven by a successful disconnect receipt.'
        : 'Connect uses the newest observed capability; a capability outlives its scan session.'}</ScanStatus>
      <ActionRow>
        <ActionButton data-testid={Ids.scan.cancelStart} title="Cancel start" onPress={() => scan.cancel('start')} disabled={!scan.canCancelStart} />
        <ActionButton data-testid={Ids.scan.cancelStop} title="Cancel stop" onPress={() => scan.cancel('stop')} disabled={!scan.canCancelStop} />
      </ActionRow>
      <WorkbenchNote size="detail">
        Observation timeout (ms); a timeout does not stop scanning. Rust validates the actual
        timeout limit; an enabled button is not native acceptance.
      </WorkbenchNote>
      <WorkbenchNote size="detail">
        Cancel is a receipt, not rollback. A consumed stop wait is never repeated. Rejected
        submission keeps the previous cancel control. Rust input/invalid_timeout leaves the
        original wait available after correcting the timeout. No automatic retry or stop.
        Close remains independent.
      </WorkbenchNote>
    </InfoPanel>
  )
}

const styles = StyleSheet.create({

  sampleViewport: { maxHeight: 160, flexGrow: 0 },
})
