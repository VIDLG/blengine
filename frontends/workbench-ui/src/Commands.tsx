import type { ComponentType } from 'react'
import type { IdVocabulary } from '../../scene-contract'
import { ActionButton, ActionRow } from './Scan'

// Keep the four main rows in their original height budget. Link facts wrap in
// the link row; inventory and pairing probes only appear on their own page.
const strips = {
  scan: [
    ['startScan', 'Start scan'], ['nextScanEvent', 'Pull next'], ['stopScan', 'Stop scan'],
    ['devicesQuery', 'Devices'],
  ],
  link: [
    ['connectPeripheral', 'Connect'], ['cancelConnect', 'Cancel connect'],
    ['disconnectPeripheral', 'Disconnect'], ['discoverGatt', 'Discover'], ['readRssi', 'RSSI'],
    ['mtuQuery', 'MTU'], ['mtuRequest', 'MTU req'], ['phyQuery', 'PHY'], ['phyRequest', 'PHY 2M'],
    ['priorityHigh', 'Priority'], ['refreshGatt', 'Refresh'],
  ],
  gatt: [
    ['gattRead', 'Read'], ['gattWrite', 'Write'], ['gattWriteNoResponse', 'Write NR'],
    ['gattSubscribe', 'Subscribe'], ['cancelGattRead', 'Cancel read'],
  ],
  notify: [
    ['pullNotification', 'Pull value'], ['disableNotifications', 'Disable'],
    ['descriptorRead', 'Read desc'], ['descriptorWrite', 'Write desc'],
  ],
  pairing: [
    ['autoConnect', 'Auto-connect'], ['createBond', 'Create bond'], ['removeBond', 'Remove bond'],
  ],
  inventory: [
    ['devicesBonded', 'Bonded inventory'], ['devicesCompanion', 'Companion inventory'],
    ['adoptPeripheral', 'Adopt'], ['adoptPlatform', 'Adopt platform'],
  ],
} as const satisfies Record<string, readonly (readonly [keyof IdVocabulary['controls'], string])[]>

type Strip = keyof typeof strips
type Control<S extends Strip> = (typeof strips)[S][number][0]
type Binding = readonly [enabled: boolean, onPress: () => void, title?: string]

export interface CommandProps {
  identifier: string
  title: string
  disabled: boolean
  onPress: () => void
}

export function CommandAction({ identifier, title, disabled, onPress }: CommandProps) {
  return <ActionButton compact data-testid={identifier} title={title} disabled={disabled} onPress={onPress} />
}

// RN wraps each button to register it on commit. No automation hooks, handles
// or command admission decisions cross into the presentation layer.
export function CommandStrip<S extends Strip>({
  strip, controls, actions, Button = CommandAction, 'data-testid': id,
}: {
  strip: S
  controls: IdVocabulary['controls']
  actions: Record<Control<S>, Binding>
  Button?: ComponentType<CommandProps>
  'data-testid': string
}) {
  const items: readonly (readonly [Control<S>, string])[] = strips[strip]
  return (
    <ActionRow compact data-testid={id}>
      {items.map(([key, label]) => {
        const [enabled, onPress, title = label] = actions[key]
        return <Button key={key} identifier={controls[key]} title={title} disabled={!enabled} onPress={onPress} />
      })}
    </ActionRow>
  )
}
