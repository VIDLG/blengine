// Compile a downstream window using both the unified `@blengine/tauri` surface
// and the low-level `@blengine/tauri/commands` Tauri IPC surface.
import {
  BLENG_ERROR_CODES,
  createBlengCentral,
  isBlengError,
  run,
} from '@blengine/tauri'
import type { BlengErrorCode, BlengScanOptions } from '@blengine/tauri'
import {
  COMMANDS,
  PLUGIN_NAME,
  beginDeviceQuery,
  beginDiscoverGatt,
  initialize,
  isFailure,
} from '@blengine/tauri/commands'
import type {
  AdapterSnapshot,
  DeviceRecord,
  Failure,
  GattService,
  ScanFilters,
  ScanFiltersInput,
} from '@blengine/tauri/commands'

const timeoutCode: BlengErrorCode = BLENG_ERROR_CODES.TIMEOUT
const scanOptions: BlengScanOptions = { serviceUuids: [], allowDuplicates: false }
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

export const smoke = {
  COMMANDS,
  PLUGIN_NAME,
  timeoutCode,
  scanOptions,
  createBlengCentral,
  isBlengError,
  run,
  inspect,
  isFailure,
  filters,
  failure,
}
