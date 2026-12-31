import { css, html } from 'react-strict-dom'
import type {
  IdVocabulary, SceneEvidence, SessionState, WorkbenchPage, WORKBENCH_PAGES,
} from '../../scene-contract'
import { ActionButton, ActionRow } from './Scan'

export const RETIREMENT_WARNING = 'Owner is closed, but cleanup failed. This is not resource-zero or a passed host gate. Starting a new session does not retry cleanup.'

// The host supplies the same projection, permissions and callbacks it registers
// for automation. Browsing is deliberately independent of session lifetime.
export function SessionHeader(props: {
  ids: IdVocabulary
  pages: typeof WORKBENCH_PAGES
  page: WorkbenchPage
  state: SessionState
  error: string | undefined
  runStatus: string
  scanLatest: string | undefined
  notifyLatest: string | undefined
  canStart: boolean
  canClose: boolean
  onNavigate: (page: WorkbenchPage) => void
  onStart: () => void
  onClose: () => void
}) {
  const { workbench, nav } = props.ids
  return (
    <>
      <html.nav style={styles.navigation}>
        {props.pages.map(([key, title]) => (
          <ActionButton key={key} compact data-testid={nav.page(key)} title={title}
            selected={props.page === title} onPress={() => props.onNavigate(title)} />
        ))}
      </html.nav>
      <html.div style={styles.status}>
        <html.span data-testid={workbench.page} style={styles.page}>{props.page}</html.span>
        <html.span data-testid={workbench.state} style={styles.state}>{props.state}</html.span>
      </html.div>
      {props.error ? <html.span data-testid={workbench.error} style={styles.error}>{props.error}</html.span> : null}
      {props.state === 'closedWithError' && (
        <html.span data-testid={workbench.retirementWarning} style={styles.error}>{RETIREMENT_WARNING}</html.span>
      )}
      <html.span data-testid={workbench.runStatus} style={styles.projection}>{props.runStatus}</html.span>
      {props.scanLatest !== undefined && (
        <html.span data-testid={workbench.scanLatest} style={styles.projection}>{props.scanLatest}</html.span>
      )}
      {props.notifyLatest !== undefined && (
        <html.span data-testid={workbench.notifyLatest} style={styles.projection}>{props.notifyLatest}</html.span>
      )}
      <ActionRow compact data-testid={workbench.sessionControls}>
        <ActionButton compact data-testid={workbench.startSession} title="Start session"
          disabled={!props.canStart} onPress={props.onStart} />
        <ActionButton compact data-testid={workbench.closeSession} title="Close session"
          disabled={!props.canClose} onPress={props.onClose} />
      </ActionRow>
    </>
  )
}

export function SessionSnapshot({ ids, snapshot, prefix = '' }: {
  ids: IdVocabulary['snapshot']
  snapshot: {
    state: string
    scanAuthorization: string
    connectionAuthorization: string
    name?: string | null | undefined
  }
  prefix?: string
}) {
  return (
    <html.div style={styles.snapshot}>
      <html.span style={styles.caption}>INIT — NOT LIVE</html.span>
      <html.span style={styles.fact} data-testid={ids.adapterState(prefix)}>{snapshot.state}</html.span>
      <html.span style={styles.fact} data-testid={ids.scanAuthorization(prefix)}>{snapshot.scanAuthorization}</html.span>
      <html.span style={styles.fact} data-testid={ids.connectionAuthorization(prefix)}>{snapshot.connectionAuthorization}</html.span>
      <html.span style={styles.fact} data-testid={ids.adapterName(prefix)}>{snapshot.name ?? 'not reported'}</html.span>
    </html.div>
  )
}

export function CommandOutcome({ ids, rssi, rssiError, gattError, gattResult, gattCancel }: {
  ids: IdVocabulary
  rssi: string
  rssiError: string | undefined
  gattError: string | undefined
  gattResult: string | undefined
  gattCancel: string | undefined
}) {
  return (
    <html.div data-testid={ids.command.outcome} style={styles.outcome}>
      <html.span data-testid={ids.rssi.value} style={styles.result}>{rssi}</html.span>
      {rssiError ? <html.span data-testid={ids.rssi.error} style={styles.failure}>{rssiError}</html.span> : null}
      {gattError ? <html.span data-testid={ids.gatt.error} style={styles.failure}>{gattError}</html.span> : null}
      {gattResult ? <html.span data-testid={ids.gatt.result} style={styles.result}>{gattResult}</html.span> : null}
      {gattCancel ? <html.span data-testid={ids.gatt.cancel} style={styles.result}>{gattCancel}</html.span> : null}
    </html.div>
  )
}

// The machine ledger must follow every pinned command. The human-readable
// evidence below it can grow, and belongs in the host's scrollable content.
export function ActionLedger({ id, text }: { id: string; text: string }) {
  return <html.span data-testid={id} style={styles.ledger}>{text}</html.span>
}

export function SessionEvidence({ ids, evidence }: {
  ids: IdVocabulary['workbench']
  evidence: Pick<SceneEvidence<unknown>, 'run' | 'omitted' | 'entries'> | undefined
}) {
  if (!evidence) {
    return <html.span data-testid={ids.lifecycleEvidence}>No run has been requested.</html.span>
  }
  return (
    <>
      <html.span data-testid={ids.evidenceRun}>{`Run ${evidence.run}`}</html.span>
      {evidence.omitted > 0 && (
        <html.span data-testid={ids.evidenceOmitted}>
          {`${evidence.omitted} earlier observations omitted from this bounded summary.`}
        </html.span>
      )}
      <html.span data-testid={ids.lifecycleEvidence}>{evidence.entries.map(entry =>
        `${entry.sequence}. ${entry.action}: ${entry.result}${entry.error === undefined ? '' : ` — ${entry.error}`}`
      ).join('\n')}</html.span>
    </>
  )
}

export function WorkbenchNote({ children, size }: { children: string; size?: 'detail' | 'compact' }) {
  return (
    <html.span style={[styles.note, size === 'detail' && styles.detail, size === 'compact' && styles.small]}>
      {children}
    </html.span>
  )
}

const styles = css.create({
  navigation: { display: 'flex', flexDirection: 'row', gap: 4 },
  status: { display: 'flex', flexDirection: 'row', alignItems: 'center', gap: 8 },
  page: { fontSize: 14, fontWeight: '700' },
  state: { fontSize: 12, fontWeight: '600' },
  error: { color: '#b42318', fontSize: 14 },
  // Use px lengths: RSD interprets a numeric line height as a font-size multiplier.
  projection: { fontSize: 9, lineHeight: '11px' },
  ledger: { fontSize: 8, lineHeight: '9px' },
  snapshot: {
    display: 'flex', flexDirection: 'row', flexWrap: 'wrap', columnGap: 10,
    backgroundColor: '#ffffff', borderRadius: 8, paddingInline: 8, paddingBlock: 4,
  },
  caption: { fontSize: 10, fontWeight: '700', color: '#50545a' },
  fact: { fontSize: 12, lineHeight: '16px', color: '#15171a' },
  outcome: { display: 'flex', flexDirection: 'column', gap: 2 },
  result: { fontSize: 11, lineHeight: '14px' },
  failure: { fontSize: 11, lineHeight: '14px', color: '#a3231f' },
  note: { color: '#50545a', fontSize: 14, lineHeight: '20px' },
  detail: { fontSize: 12, lineHeight: '16px' },
  small: { fontSize: 10, lineHeight: '13px' },
})
