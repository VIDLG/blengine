import { css, html } from 'react-strict-dom'
import type { ActionProps, DeviceListProps, RowProps, ScanOverviewProps, StatusProps } from './props'

export function ActionRow({ children, compact, 'data-testid': id }: RowProps) {
  return (
    <html.div data-testid={id} style={[styles.row, compact && styles.tight]}>
      {children}
    </html.div>
  )
}

export function ActionButton({
  'data-testid': id, title, accessibilityLabel, disabled = false, onPress, compact, selected,
}: ActionProps) {
  return (
    <html.button
      type="button"
      data-testid={id}
      aria-label={accessibilityLabel ?? title}
      aria-disabled={disabled}
      aria-selected={selected}
      disabled={disabled}
      onClick={() => onPress()}
      style={[styles.button, compact && styles.compact, selected && styles.selected, disabled && styles.disabled]}
    >
      {compact ? <html.span style={styles.commandLabel}>{title}</html.span> : title}
    </html.button>
  )
}

export function ScanStatus({ children, error, live, 'data-testid': id }: StatusProps) {
  return (
    <html.span
      data-testid={id}
      aria-live={live ? 'polite' : 'off'}
      style={[styles.status, error && styles.error]}
    >
      {children}
    </html.span>
  )
}

export function ScanOverview({ phase, resultCount, link, gatt, notifications }: ScanOverviewProps) {
  const readings = { Scan: phase, Link: link, GATT: gatt, Notifications: notifications }
  return (
    <html.div style={styles.row}>
      {Object.entries(readings).map(([label, reading]) => reading && (
        <html.div key={label} style={styles.fact}>
          <html.span style={styles.label}>{label}</html.span>
          <html.span data-testid={reading.id} aria-live="polite" style={styles.value}>{reading.value}</html.span>
        </html.div>
      ))}
      <html.div style={styles.fact}>
        <html.span style={styles.label}>Result rows</html.span>
        <html.span style={styles.value}>{String(resultCount)}</html.span>
      </html.div>
    </html.div>
  )
}

// A bounded, preformatted observation history has no row-level capability. Only
// hosts that supply a callback for a particular sighting can offer Connect.
export function DeviceList(props: DeviceListProps) {
  const rowId = props['data-testid']
  if ('samples' in props) {
    return <html.code data-testid={rowId} style={styles.reading}>{props.samples.join('\n\n')}</html.code>
  }
  const { devices } = props
  return (
    <html.ul style={styles.list}>
      {devices.map(device => (
        <html.li key={device.key} data-testid={rowId} style={[styles.row, styles.device]}>
          <html.code style={[styles.reading, styles.deviceText]}>
            {`${device.rssi == null ? '?' : `${device.rssi} dBm`} ${device.name ?? '(unnamed)'}${device.details ?? ''}`}
          </html.code>
          <ActionButton
            title="Connect"
            accessibilityLabel={device.connectLabel ?? 'Connect'}
            onPress={device.onConnect}
            disabled={device.disabled === true}
          />
        </html.li>
      ))}
    </html.ul>
  )
}

const styles = css.create({
  row: {
    display: 'flex', flexDirection: 'row', flexWrap: 'wrap', alignItems: 'center', gap: 8,
  },
  tight: { gap: 4, alignItems: 'stretch' },
  button: {
    display: 'flex', alignItems: 'center', justifyContent: 'center', boxSizing: 'border-box',
    minHeight: 40, paddingInline: 12, paddingBlock: 6, borderWidth: 0, borderRadius: 6,
    backgroundColor: '#234c9c', color: '#ffffff', fontSize: 14, fontWeight: '600',
    cursor: 'pointer',
  },
  // The wrapping console has a fixed viewport budget. Preserve the full accessible
  // name even when a long command (for example a retry) has to fit on one line.
  compact: {
    flexGrow: 1, flexShrink: 1, flexBasis: 72, minWidth: 0, minHeight: 28,
    paddingInline: 4, paddingBlock: 3, backgroundColor: '#d9e2f7', color: '#15171a',
  },
  commandLabel: { fontSize: 10, lineHeight: '13px', lineClamp: 1, minWidth: 0 },
  selected: { backgroundColor: '#234c9c', color: '#ffffff' },
  disabled: { color: '#50545a', backgroundColor: '#eceef2', cursor: 'default' },
  fact: {
    display: 'flex', flexDirection: 'column', gap: 2, paddingInline: 8, paddingBlock: 4,
    borderStyle: 'solid', borderWidth: 0, borderInlineStartWidth: 3, borderColor: '#6589c9',
  },
  label: { fontSize: 12, fontWeight: '500', opacity: 0.8 },
  value: { fontSize: 14, fontWeight: '600' },
  status: { fontSize: 14 },
  error: { color: '#b42318' },
  list: { display: 'flex', flexDirection: 'column', gap: 4 },
  device: { paddingBlock: 4 },
  reading: { fontSize: 13, minWidth: 0 },
  deviceText: { flexShrink: 1 },
})
