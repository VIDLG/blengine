import React from 'react'
import { Ids } from './ids'
import { StyleSheet, View } from 'react-native'
import { CommandStrip, WorkbenchNote } from '@blengine/workbench-ui'
import { CommandButton } from './CommandConsole'
import type { useManualScan } from './useManualScan'

type Controller = ReturnType<typeof useManualScan>

/**
 * Capabilities that are not part of the observation main line.
 *
 * They live on their own page for a structural reason: `CommandConsole` is a fixed-height
 * machine surface, and every family added to it costs a wrapped row that can push a later
 * control out of the viewport — where Android renders nothing at all. Probe families also
 * carry a different risk: a radio change or a pairing prompt is not an observation step, so
 * it should not share the surface that seventeen observation scenes already depend on.
 */
export function ProbeConsole({ scan }: { scan: Controller }): React.JSX.Element {
  return (
    <View testID={Ids.probe.console} accessible={false} style={styles.console}>
      <CommandStrip strip="pairing" data-testid={Ids.probe.autoStrip} controls={Ids.controls}
        Button={CommandButton} actions={{
          autoConnect: [scan.canAutoConnect, () => void scan.autoConnect()],
          createBond: [scan.canCreateBond, () => void scan.createBond()],
          removeBond: [scan.canRemoveBond, () => void scan.removeBond()],
        }} />
      <CommandStrip strip="inventory" data-testid={Ids.probe.inventoryStrip} controls={Ids.controls}
        Button={CommandButton} actions={{
          devicesBonded: [scan.canQueryInventory, () => void scan.queryDevices('bonded')],
          devicesCompanion: [scan.canQueryInventory, () => void scan.queryDevices('companion')],
          adoptPeripheral: [scan.canAdopt, scan.adoptPeripheral],
          adoptPlatform: [scan.canAdoptPlatform, () => void scan.adoptPlatform()],
        }} />
      <WorkbenchNote size="compact">
        Auto-connect is a standing request: the scene asks while the peer is absent, then proves
        the link appears only after the peer returns. Unsupported is a platform answer. Adopt turns
        one key from the last inventory you listed into a peripheral capability; it connects nothing.
        Adopt platform re-addresses the same peer by the platform's own identity, without scanning.
      </WorkbenchNote>
    </View>
  )
}

const styles = StyleSheet.create({
  console: { gap: 3 },

})
