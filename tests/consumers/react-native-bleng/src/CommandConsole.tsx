import React from 'react'
import { Ids } from './ids'
import { StyleSheet, Text, TextInput, View } from 'react-native'
import { CommandAction, CommandOutcome, CommandStrip, type CommandProps } from '@blengine/workbench-ui'
import type { useManualScan } from './useManualScan'
import { useHarnessNodes } from './sceneHarnessRegistry'

type Controller = ReturnType<typeof useManualScan>

/** Keep registration in the native host; the shared button exposes the same disabled state. */
export function CommandButton(props: CommandProps): React.JSX.Element {
  const { identifier, title, onPress, disabled } = props
  useHarnessNodes({
    [identifier]: {
      text: () => title,
      disabled: () => disabled === true,
      press: () => {
        if (disabled !== true) onPress()
      },
    },
  })
  return <CommandAction {...props} />
}

/** One labelled input in the console; the label is the machine-visible name. */
function CommandInput({ identifier, label, value, onChangeText, keyboardType }: {
  identifier: string
  label: string
  value: string
  onChangeText: (value: string) => void
  keyboardType?: 'number-pad'
}): React.JSX.Element {
  useHarnessNodes({
    [identifier]: {
      text: () => value,
      disabled: () => false,
      setText: onChangeText,
    },
  })
  return (
    <View style={styles.inputRow}>
      <Text style={styles.inputLabel}>{label}</Text>
      <TextInput
        testID={identifier}
        accessibilityLabel={label}
        keyboardType={keyboardType}
        autoCapitalize="none"
        autoCorrect={false}
        value={value}
        onChangeText={onChangeText}
        style={styles.input}
      />
    </View>
  )
}

/**
 * The run's entire command surface, pinned.
 *
 * A UI scene must never scroll to reach an action. Scroll position is a rendering detail:
 * a drag is only as accurate as the automation server's gesture injection, and every
 * panel a scene has to walk past is another chance to land short. So the commands live in
 * one bounded block that is never inside a scroll container, and the narration, topology
 * index and sample lists — which only a human reads — are the scrollable content.
 *
 * The layout is therefore load-bearing, not cosmetic: `assertNoneOf` in the host suite
 * requires this scene to reach its commands with zero gestures.
 */
export function CommandConsole({ scan, writeText, setWriteText }: {
  scan: Controller
  writeText: string
  setWriteText: (value: string) => void
}): React.JSX.Element {
  const rssiText = scan.view.rssi === undefined ? 'RSSI not read' : `${scan.view.rssi} dBm`
  useHarnessNodes({
    [Ids.rssi.value]: { text: () => rssiText },
    [Ids.rssi.error]: scan.view.rssiError ? { text: () => scan.view.rssiError ?? '' } : undefined,
    [Ids.gatt.error]: scan.view.gattError ? { text: () => scan.view.gattError ?? '' } : undefined,
    [Ids.gatt.result]: scan.view.gattResult ? { text: () => scan.view.gattResult ?? '' } : undefined,
    [Ids.gatt.cancel]: scan.view.gattCancel ? { text: () => scan.view.gattCancel ?? '' } : undefined,
  })
  return (
    <View testID={Ids.command.console} accessible={false} style={styles.console}>
      <CommandStrip strip="scan" data-testid={Ids.scan.primaryControls} controls={Ids.controls}
        Button={CommandButton} actions={{
          startScan: [scan.canStart, scan.start],
          nextScanEvent: [scan.canPull, scan.pull],
          stopScan: [scan.canStop, scan.stop, scan.stopTitle],
          devicesQuery: [scan.canQueryDevices, () => void scan.queryDevices()],
        }} />
      <CommandStrip strip="link" data-testid={Ids.link.controls} controls={Ids.controls}
        Button={CommandButton} actions={{
          connectPeripheral: [scan.canConnect, scan.connect],
          cancelConnect: [scan.canCancelConnect, scan.cancelConnect],
          disconnectPeripheral: [scan.canDisconnect, scan.disconnect],
          discoverGatt: [scan.canDiscoverGatt, scan.discover],
          readRssi: [scan.canReadRssi, scan.readRssi],
          mtuQuery: [scan.canLinkFact, () => void scan.queryMtu()],
          mtuRequest: [scan.canLinkFact, () => void scan.requestMtu()],
          phyQuery: [scan.canLinkFact, () => void scan.queryPhy()],
          phyRequest: [scan.canLinkFact, () => void scan.requestPhy()],
          priorityHigh: [scan.canLinkFact, () => void scan.requestHighPriority()],
          refreshGatt: [scan.canLinkFact, () => void scan.refreshGattCache()],
        }} />
      <CommandInput identifier={Ids.controls.gattTarget} label="characteristic UUID"
        value={scan.gattTarget} onChangeText={scan.setGattTarget} />
      <CommandStrip strip="gatt" data-testid={Ids.gatt.actionStrip} controls={Ids.controls}
        Button={CommandButton} actions={{
          gattRead: [scan.canReadGatt, () => scan.read(scan.gattTarget)],
          gattWrite: [scan.canWriteGatt, () => scan.write(scan.gattTarget, writeText)],
          gattWriteNoResponse: [scan.canWriteNoResponse, () => scan.writeNoResponse(scan.gattTarget, writeText)],
          gattSubscribe: [scan.canEnableNotifications, () => void scan.enableNotifications(scan.gattTarget)],
          cancelGattRead: [scan.canCancelGattRead, () => void scan.cancelRead()],
        }} />
      {/* What the commands above reported, pinned for the same reason they are: a scene has
          to read the outcome it just caused, and content is not readable without a
          gesture. A value that exists but is scrolled out of view is not an observation a
          UI scene can make, so the outcome lives here and not in the GATT panel. */}
      <CommandOutcome ids={Ids} rssi={rssiText} rssiError={scan.view.rssiError}
        gattError={scan.view.gattError} gattResult={scan.view.gattResult} gattCancel={scan.view.gattCancel} />
      <CommandInput identifier={Ids.controls.gattWriteValue} label="write payload"
        value={writeText} onChangeText={setWriteText} />
      <CommandInput identifier={Ids.controls.descriptorTarget} label="descriptor UUID"
        value={scan.descriptorTarget} onChangeText={scan.setDescriptorTarget} />
      <CommandStrip strip="notify" data-testid={Ids.notify.actionStrip} controls={Ids.controls}
        Button={CommandButton} actions={{
          pullNotification: [scan.canPullNotification, scan.pullNotification],
          disableNotifications: [scan.canDisableNotifications, scan.disableNotifications],
          descriptorRead: [scan.canReadDescriptor, () => void scan.readDescriptor()],
          descriptorWrite: [scan.canWriteDescriptor && (scan.isCccdTarget || writeText.length > 0),
            () => void scan.writeDescriptor(writeText)],
        }} />
      <CommandInput identifier={Ids.controls.scanObservationTimeout} label="timeout ms"
        keyboardType="number-pad" value={scan.timeoutText}
        onChangeText={scan.setTimeoutText} />
      <CommandInput identifier={Ids.controls.scanServiceFilter} label="service filter"
        value={scan.filterText} onChangeText={scan.setFilterText} />
    </View>
  )
}

const styles = StyleSheet.create({
  console: { gap: 3 },

  inputRow: { flexDirection: 'row', alignItems: 'center', gap: 6 },
  inputLabel: { color: '#50545a', fontSize: 10, lineHeight: 13, flexBasis: 96 },
  input: {
    flexGrow: 1, minHeight: 30, paddingHorizontal: 6, paddingVertical: 2,
    fontSize: 11, color: '#15171a', backgroundColor: '#ffffff', borderRadius: 6,
  },
})
