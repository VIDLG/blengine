import type { ReactNode } from 'react'
import { css, html } from 'react-strict-dom'
import { ScanStatus } from './Scan'
import type { GattDetailsProps, NotificationHistoryProps } from './props'

export function InfoPanel({ children, 'data-testid': id }: { children: ReactNode; 'data-testid'?: string | undefined }) {
  return <html.div style={styles.group} data-testid={id}>{children}</html.div>
}

// Topology is a rendering, not an address book. A host can attach actions to its
// own service/session without mapping a displayed UUID back to a handle.
export function GattDetails({
  'data-testid': id, topology, summaryId, rows, rowsId, value, children,
}: GattDetailsProps) {
  return (
    <InfoPanel data-testid={id}>
      {topology !== undefined && (
        <ScanStatus data-testid={summaryId}>
          {topology === null
            ? 'No topology discovered for the current link.'
            : `${topology.services} services, ${topology.characteristics} characteristics; ${topology.omitted} not addressable from this screen.`}
        </ScanStatus>
      )}
      {(rows.length > 0 || topology !== undefined) && (
        <html.code data-testid={rowsId} style={styles.rows}>{rows.join('\n') || 'none'}</html.code>
      )}
      {value != null && <html.code style={styles.value}>{value}</html.code>}
      {children}
    </InfoPanel>
  )
}

export function NotificationHistory({ mode, total, samples, error, ids, children }: NotificationHistoryProps) {
  const omitted = Math.max(0, total - samples.length)
  return (
    <InfoPanel data-testid={ids.panel}>
      <ScanStatus data-testid={ids.mode}>
        {mode === undefined ? 'Actual mode not reported' : `Actual mode: ${mode}`}
      </ScanStatus>
      <ScanStatus data-testid={ids.count}>{`${total} values received; ${omitted} omitted (latest 8 only).`}</ScanStatus>
      <html.code style={styles.rows} data-testid={ids.samples}>{samples.join('\n') || 'none'}</html.code>
      {error ? <ScanStatus data-testid={ids.error} error>{error}</ScanStatus> : null}
      {children}
    </InfoPanel>
  )
}

const styles = css.create({
  group: { display: 'flex', flexDirection: 'column', minWidth: 0, gap: 4 },
  rows: { fontSize: 13 },
  value: { fontSize: 13, fontWeight: '600' },
})
