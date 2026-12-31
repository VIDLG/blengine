import React, { useEffect, useRef, useState } from 'react'
import { Ids } from './ids'
import { Keyboard, ScrollView, StyleSheet, Text, View } from 'react-native'
import {
  ActionLedger, RETIREMENT_WARNING, SessionEvidence, SessionHeader, SessionSnapshot, WorkbenchNote,
} from '@blengine/workbench-ui'
import { initialWindowMetrics, SafeAreaProvider, SafeAreaView } from 'react-native-safe-area-context'
import { createBlengCentral } from '@blengine/react-native-bleng'
import type { BlengAdapterSnapshot, BlengCentral } from '@blengine/react-native-bleng'
import {
  GattPanel, ManualScanDetails, NotifyPanel, ScanConfiguration, ScanSummary,
} from './ManualScan'
import { CommandConsole } from './CommandConsole'
import { ProbeConsole } from './ProbeConsole'
import {
  DEFAULT_WRITE_TEXT, WORKBENCH_PAGES, recordAction, settleAction, workbenchRunStatus,
} from '@blengine/scene-contract'
import type {
  ActionResult, LedgerAction, SceneEvidence, SessionState, WorkbenchPage,
} from '@blengine/scene-contract'
import { encodeActionLedger } from './actionLedger'
import { useManualScan } from './useManualScan'

import {
  closeErrorText,
  harnessOwnerAvailable,
  notifyHarnessEpochMounted,
  setHarnessResetHandler,
  trackPendingCentralClose,
  useHarnessNodes,
  useHarnessOwnerAvailable,
} from './sceneHarnessRegistry'
import type { HarnessNode } from './sceneHarnessRegistry'
import { startSceneWatcher } from './sceneRunner'

type RunEvidence = SceneEvidence<BlengAdapterSnapshot>

const pages = WORKBENCH_PAGES

// Fixed phase labels only: diagnostics must not become a result/identity API.
function traceClosePhase(phase: string): void {
  try {
    console.info(`BLENG_TEST_CLOSE phase=${phase} monotonicMs=${performance.now()}`)
  } catch {
    // A diagnostic sink must not change operation submission or settlement.
  }
}

function traceNavigationPhase(phase: 'request' | 'commit', page: WorkbenchPage): void {
  try {
    console.info(`BLENG_TEST_NAV phase=${phase} page=${page} monotonicMs=${performance.now()}`)
  } catch {
    // Logging must not prevent navigation or interrupt a pending run.
  }
}

export default function App(): React.JSX.Element {
  const [harnessEpoch, setHarnessEpoch] = useState(0)

  useEffect(() => {
    setHarnessResetHandler(() => {
      setHarnessEpoch(epoch => epoch + 1)
    })
    const stopWatcher = startSceneWatcher()
    return () => {
      stopWatcher()
      setHarnessResetHandler(undefined)
    }
  }, [])

  return (
    <SafeAreaProvider initialMetrics={initialWindowMetrics}>
      <Workbench key={harnessEpoch} epoch={harnessEpoch} />
    </SafeAreaProvider>
  )
}

// A synchronous bridge fault must reach the same receipt as a rejected close promise.
async function closeCentral(central: BlengCentral): Promise<void> {
  await central.close()
}

function Workbench({ epoch }: { epoch: number }): React.JSX.Element {
  // Run ownership lives above the view switch. Browsing never creates, retires or replaces it.
  const centralRef = useRef<BlengCentral | undefined>(undefined)
  const lastClose = useRef<Promise<void> | undefined>(undefined)
  const ownerAvailable = useHarnessOwnerAvailable()
  const actionPending = useRef(false)
  const runCounter = useRef(0)
  const actionCounter = useRef(0)
  const [page, setPage] = useState<WorkbenchPage>('Tests')
  const [state, setState] = useState<SessionState>('idle')
  const [snapshot, setSnapshot] = useState<BlengAdapterSnapshot>()
  const [error, setError] = useState<string>()
  const [evidence, setEvidence] = useState<RunEvidence>()
  const busy = state === 'starting' || state === 'closing'

  // Post-commit JS observation, not a native frame/accessibility acknowledgement.
  useEffect(() => { traceNavigationPhase('commit', page) }, [page])

  const record = (action: LedgerAction, newRun = false): number => {
    const sequence = ++actionCounter.current
    if (newRun) ++runCounter.current
    const run = runCounter.current
    setEvidence(previous => recordAction(previous, run, sequence, action))
    return sequence
  }

  const settle = (sequence: number, result: ActionResult, detail?: string): void => {
    setEvidence(current => current && settleAction(current, sequence, result, detail))
  }

  const scan = useManualScan({ centralRef, centralReady: state === 'started' && !!snapshot,
    controlsEnabled: state === 'started' && !!snapshot, record, settle })
  const scanOwnerClosingRef = useRef(scan.ownerClosing)
  scanOwnerClosingRef.current = scan.ownerClosing

  useEffect(() => notifyHarnessEpochMounted(epoch, () => lastClose.current), [epoch])

  // If a batched scene fails before tapping `close-session`, resetting `<Workbench />` must
  // still retire any live native Central so the platform single-owner lease cannot leak into
  // subsequent scenes in the same process.
  useEffect(() => () => {
    const central = centralRef.current
    scanOwnerClosingRef.current()
    centralRef.current = undefined
    // Join a manual close, including one that rejected after logical closure. Only an
    // explicit retry on the same workbench can replace that receipt.
    const closing = lastClose.current ?? (central && closeCentral(central))
    if (closing) trackPendingCentralClose(closing)
  }, [])
  // Write payload is a screen input, not run state. The declared characteristic lives in
  // the scan controller, because the projection resolves it against its own topology.
  const [writeText, setWriteText] = useState(DEFAULT_WRITE_TEXT)
  const runStatus = workbenchRunStatus(state, page, scan)

  const start = async (): Promise<void> => {
    if (actionPending.current || snapshot || !harnessOwnerAvailable()) return
    actionPending.current = true
    const sequence = record('start', !centralRef.current)
    if (!centralRef.current) {
      // An operator may explicitly replace a logically closed owner. Its failed cleanup
      // must still block automation, even if the replacement later closes cleanly.
      if (lastClose.current) trackPendingCentralClose(lastClose.current)
      lastClose.current = undefined
      scan.reset()
      setWriteText(DEFAULT_WRITE_TEXT)
    }
    setPage('Current run')
    setState('starting')
    setError(undefined)
    try {
      const central = centralRef.current ?? createBlengCentral()
      centralRef.current = central
      const initialized = await central.initialize()
      setSnapshot(initialized)
      setEvidence(current => current && { ...current, snapshot: { ...initialized } })
      settle(sequence, 'succeeded')
      setState('started')
    } catch (cause) {
      const detail = cause instanceof Error ? cause.message : String(cause)
      settle(sequence, 'failed', detail)
      setError(detail)
      setState('failed')
    } finally {
      actionPending.current = false
    }
  }

  const close = async (): Promise<void> => {
    if (actionPending.current) return
    const central = centralRef.current
    if (!central) {
      setState(previous => previous === 'closedWithError' ? previous : 'closed')
      return
    }
    actionPending.current = true
    const sequence = record('close')
    scan.ownerClosing()
    setState('closing')
    setError(undefined)
    try {
      traceClosePhase('js.close.call')
      const pendingClose = closeCentral(central)
      lastClose.current = pendingClose
      traceClosePhase('js.close.promise')
      await pendingClose
      traceClosePhase('js.close.receipt')
      lastClose.current = undefined
      scan.ownerClosed()
      centralRef.current = undefined
      setSnapshot(undefined)
      settle(sequence, 'succeeded')
      setState('closed')
    } catch (cause) {
      traceClosePhase('js.close.rejected')
      const detail = closeErrorText(cause)
      if (central.isClosed) {
        // Logical closure retires controls even when cleanup failed; keep that failure visible.
        scan.ownerClosed()
        centralRef.current = undefined
        setSnapshot(undefined)
        settle(sequence, 'failed', detail)
        setError(detail)
        setState('closedWithError')
        return
      }
      settle(sequence, 'failed', detail)
      setError(detail)
      setState('failed')
    } finally {
      actionPending.current = false
      traceClosePhase('js.close.finally')
    }
  }

  const actionLedgerText = encodeActionLedger(evidence?.entries ?? [], evidence?.omitted ?? 0)
  const scanLatest = scan.view.total > 0 ? scan.view.samples.at(-1) ?? '' : undefined
  const notifyLatest = scan.view.notifyTotal > 0 ? scan.view.notifySamples.at(-1) ?? '' : undefined
  const canStart = !busy && !snapshot && ownerAvailable
  const navigate = (title: WorkbenchPage) => {
    traceNavigationPhase('request', title)
    setPage(title)
  }
  const workbenchHarnessNodes: Record<string, HarnessNode | undefined> = {
    [Ids.workbench.title]: { text: () => 'BLEngine RN Test Host', press: () => { Keyboard.dismiss() } },
    [Ids.workbench.page]: { text: () => page },
    [Ids.workbench.state]: { text: () => state },
    [Ids.workbench.error]: error ? { text: () => error } : undefined,
    [Ids.workbench.retirementWarning]: state === 'closedWithError'
      ? { text: () => RETIREMENT_WARNING }
      : undefined,
    [Ids.workbench.runStatus]: { text: () => runStatus },
    [Ids.workbench.scanLatest]: scanLatest === undefined ? undefined : { text: () => scanLatest },
    [Ids.workbench.notifyLatest]: notifyLatest === undefined ? undefined : { text: () => notifyLatest },
    [Ids.workbench.startSession]: {
      text: () => 'Start session',
      disabled: () => !canStart,
      press: () => { void start() },
    },
    [Ids.workbench.closeSession]: {
      text: () => 'Close session',
      disabled: () => busy,
      press: () => { void close() },
    },
    [Ids.workbench.actionLedger]: { text: () => actionLedgerText },
  }
  for (const [identifier, title] of pages) {
    workbenchHarnessNodes[Ids.nav.page(identifier)] = {
      text: () => title,
      disabled: () => false,
      press: () => navigate(title),
    }
  }
  useHarnessNodes(workbenchHarnessNodes)

  return (
    <SafeAreaView style={styles.safeArea} mode="padding" edges={['top', 'right', 'bottom', 'left']}>
      <View style={styles.container}>
        {/* ── Pinned: the machine surface ───────────────────────────────────────────
            Everything a UI scene reads or acts on lives here, outside every scroll
            container. Android omits off-viewport ScrollView children from the
            accessibility tree, so content a scene had to reach would have to be
            scrolled to — and a gesture is only as accurate as the automation server's
            injection. Keeping this block small enough to fit is therefore a hard
            requirement of the design, not a layout preference. */}
        {/* The title is also the App's tap-to-dismiss surface. A scene sets text fields,
            and the software keyboard it raises covers the lower half of the screen — where
            pinned controls live, so those controls are present, enabled and unreachable. The
            value is already applied on every keystroke, so the keyboard has no further job;
            the native scene driver retires it by tapping this title. Plans never tap it. */}
        <Text testID={Ids.workbench.title} onPress={() => { Keyboard.dismiss() }} style={styles.eyebrow}>BLEngine RN Test Host</Text>
        <SessionHeader
          ids={Ids} pages={pages} page={page} state={state} error={error}
          runStatus={runStatus} scanLatest={scanLatest} notifyLatest={notifyLatest}
          canStart={canStart} canClose={!busy} onNavigate={navigate} onStart={start} onClose={close}
        />
        {page === 'Current run' && snapshot ? (
          // The initialization snapshot is a run-level fact, not content: a scene reads
          // all of it as one block and cannot proceed without it.
          <SnapshotCard snapshot={snapshot} />
        ) : null}
        {page === 'Evidence' && evidence?.snapshot ? (
          // The same facts, pinned on Evidence too: a scene re-verifies the snapshot after
          // closing the run, and content would make that re-verification a gesture.
          <SnapshotCard snapshot={evidence.snapshot} prefix="evidence-" />
        ) : null}
        {page === 'Current run' ? (
          <CommandConsole scan={scan} writeText={writeText} setWriteText={setWriteText} />
        ) : null}
        {page === 'Probe' ? <ProbeConsole scan={scan} /> : null}
        {/* ── Machine ledger, last in the pinned block ─────────────────────────────
            A scene has to establish that the App recorded the actions it dispatched, but
            `lifecycle-evidence` is prose inside the scroll container, which a scene may
            not read. The same bounded list is therefore published here as machine data.
            It is the last pinned node on purpose: it grows with the run, and everything a
            scene taps must stay above it.
            ─────────────────────────────────────────────────────────────────────── */}
        <ActionLedger id={Ids.workbench.actionLedger} text={actionLedgerText} />
        {/* ── Content: everything a human reads ─────────────────────────────────────
            Narration, the topology index, bounded sample lists and history. It may be
            arbitrarily long because nothing machine-relevant lives in it. */}
        <ScrollView testID={Ids.workbench.content} contentContainerStyle={styles.content}>
          {page === 'Tests' ? (
            <>
              <WorkbenchNote>
                Session lifecycle observes initialization, then explicit close. Starting a new session
                replaces the previous UI evidence; browsing does not run BLE commands.
              </WorkbenchNote>
              <WorkbenchNote>
                Scan, connection, GATT discovery, characteristic read/write and notification
                subscription are explicit manual typed flows in Current run. The RF full-suite is
                not migrated. These UI observations do not replace the legacy RF suite or host
                verdict.
              </WorkbenchNote>
            </>
          ) : null}
          {page === 'Current run' ? (
            <>
              <WorkbenchNote>
                Initialization is not a guarantee that Bluetooth is powered on or access is granted.
                Switching views leaves this run and pending operations intact.
              </WorkbenchNote>
              <ScanConfiguration scan={scan} />
              <GattPanel scan={scan} />
              <NotifyPanel scan={scan} />
              <ManualScanDetails scan={scan} />
              <ScanSummary scan={scan} />
            </>
          ) : null}
          {page === 'Probe' ? (
            <>
              <WorkbenchNote>
                Capabilities that are not part of the observation main line. They are pinned on
                their own page so the Current run console keeps its fixed height, and because a
                radio change or a pairing prompt is a different risk from an observation step.
              </WorkbenchNote>
              <WorkbenchNote>
                Each probe states the platform's own answer: doing it, or refusing it as a
                capability this OS does not have — never a timeout in place of either.
              </WorkbenchNote>
            </>
          ) : null}
          {page === 'Evidence' ? (
            <>
              <WorkbenchNote>
                UI observations only — not a host verdict, RF result or proof of native resource-zero.
                Kept in this App runtime until the next explicit session; not persisted across reload.
              </WorkbenchNote>
              <SessionEvidence ids={Ids.workbench} evidence={evidence} />
              {evidence ? <ScanSummary scan={scan} /> : null}
            </>
          ) : null}
        </ScrollView>
      </View>
    </SafeAreaView>
  )
}

function SnapshotCard({ snapshot, prefix = '' }: {
  snapshot: BlengAdapterSnapshot
  prefix?: string
}): React.JSX.Element {
  useHarnessNodes({
    [Ids.snapshot.adapterState(prefix)]: { text: () => snapshot.state },
    [Ids.snapshot.scanAuthorization(prefix)]: { text: () => snapshot.scanAuthorization },
    [Ids.snapshot.connectionAuthorization(prefix)]: { text: () => snapshot.connectionAuthorization },
    [Ids.snapshot.adapterName(prefix)]: { text: () => snapshot.name ?? 'not reported' },
  })
  return <SessionSnapshot ids={Ids.snapshot} snapshot={snapshot} prefix={prefix} />
}

const styles = StyleSheet.create({
  safeArea: { flex: 1, backgroundColor: '#f7f8fa' },
  // The pinned block has a hard budget: everything a scene reads or taps must fit the screen,
  // because Android omits off-viewport children from the accessibility tree. These gaps are the
  // slack that keeps a grown projection or ledger on screen; a new pinned control spends it.
  container: { flex: 1, padding: 8, gap: 4 },
  content: { gap: 12, paddingBottom: 24 },

  eyebrow: { color: '#5865f2', fontSize: 10, fontWeight: '700', letterSpacing: 1 },

})
