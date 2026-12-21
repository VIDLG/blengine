// Compile a downstream window using only the installed guest's public entry.
import {
  COMMANDS,
  PLUGIN_NAME,
  beginDeviceQuery,
  beginDiscoverGatt,
  initialize,
  isFailure,
} from '@blengine/tauri-bleng'
import type {
  AdapterSnapshot,
  DeviceRecord,
  Failure,
  GattService,
  ScanFilters,
  ScanFiltersInput,
} from '@blengine/tauri-bleng'

const serviceUuids: ScanFilters['serviceUuids'] = []
const filters: ScanFiltersInput = { serviceUuids, allowDuplicates: false }
const failure: Failure = {
  domain: 'delivery',
  code: 'delivery.pull_busy',
  message: 'another pull is outstanding',
}

async function inspect(connection: string) {
  const adapter: AdapterSnapshot = (await initialize()).adapter
  const query = await beginDeviceQuery('connected')
  const devices: DeviceRecord[] = await query.wait()
  const discovery = await beginDiscoverGatt(connection)
  const services: GattService[] = (await discovery.wait()).services
  return { adapter, devices, services }
}

// @ts-expect-error The generated predicate must still reject strings through ScanFiltersInput.
const invalidFilters: ScanFiltersInput = { allowDuplicates: 'false' }

export const smoke = { COMMANDS, PLUGIN_NAME, inspect, isFailure, filters, failure }
