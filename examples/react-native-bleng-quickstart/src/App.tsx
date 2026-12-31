/**
 * A minimal, complete BLE Central over `@blengine/react-native-bleng`.
 *
 * What it shows, in the order a real screen needs it:
 *
 * 1. create the central and read the adapter snapshot (no scan yet);
 * 2. scan with one bounded pull loop and an explicit stop;
 * 3. connect to one advertisement, then observe the link's own end;
 * 4. discover GATT, read the first readable characteristic;
 * 5. subscribe with the mode the peer advertises, pull values, disable before disconnecting;
 * 6. disconnect and close.
 *
 * The component itself only renders and wires; the commands live in `screen.ts`. That split is
 * what keeps this component React Compiler clean, so the compiler's memoization actually applies
 * here instead of bailing out on imperative code.
 */
import React, { useEffect, useState } from 'react'
import { ScrollView, StyleSheet, Text } from 'react-native'
import {
  ActionButton, ActionRow, DeviceList, GattDetails, ScanOverview, ScanStatus,
} from '../../../frontends/workbench-ui'

import { createScreenController, initial } from './screen'
import type { Screen } from './screen'

export default function App(): React.JSX.Element {
  const [screen, setScreen] = useState<Screen>(initial)
  // `setScreen` is referentially stable, so this initializer runs once per mounted screen: the
  // controller owns every capability, and the component owns only what the engine reported.
  const [controller] = useState(() => createScreenController(setScreen))

  useEffect(() => {
    void controller.initialize()
    // Leaving the screen must not leave observation running.
    return () => void controller.close()
  }, [controller])

  return (
    <ScrollView contentContainerStyle={styles.page}>
      <Text style={styles.title}>BLEngine quickstart</Text>
      <ScanStatus live>{`adapter: ${screen.adapter}`}</ScanStatus>
      {screen.error ? <ScanStatus error live>{screen.error}</ScanStatus> : null}

      <ActionRow>
        <ActionButton
          title={screen.scanning ? 'Stop scan' : 'Scan'}
          onPress={() => void (screen.scanning ? controller.stopScan() : controller.startScan())}
        />
        <ActionButton
          title="Disconnect"
          onPress={() => void controller.disconnect()}
          disabled={screen.link !== 'connected'}
        />
      </ActionRow>

      <ScanOverview
        phase={{ value: screen.scanning ? 'scanning' : 'not scanning' }}
        link={{ value: screen.link }}
        resultCount={screen.devices.length}
      />
      <DeviceList
        devices={screen.devices.map((advertisement, sighting) => ({
          key: `${advertisement.peripheral.key}-${sighting}`,
          name: advertisement.localName,
          rssi: advertisement.rssi,
          connectLabel: `Connect ${advertisement.localName ?? '(unnamed)'} `
            + `rssi=${advertisement.rssi ?? 'not reported'}`,
          onConnect: () => void controller.connect(advertisement),
          disabled: screen.link === 'connecting' || screen.link === 'connected',
        }))}
      />

      <GattDetails rows={screen.services} value={screen.value}>
        {screen.link === 'connected' ? (
          <ActionRow>
            <ActionButton title="Discover + read" onPress={() => void controller.discoverAndRead()} />
            <ActionButton title="Subscribe" onPress={() => void controller.subscribe()} />
          </ActionRow>
        ) : null}
        {screen.values > 0 ? (
          <ScanStatus>{`values received: ${screen.values}`}</ScanStatus>
        ) : null}
      </GattDetails>
    </ScrollView>
  )
}

const styles = StyleSheet.create({
  page: { padding: 16, gap: 8 },
  title: { fontSize: 20, fontWeight: '600' },

})
