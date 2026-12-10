// A downstream React Native program, compiled against the *installed tarball*:
// nothing here may reach into the package's source checkout, and nothing may need the
// repository's tsconfig.
import {
  createBlengCentral,
  failureReason,
  isBlengError,
  isBlengTimeout,
  run,
} from '@blengine/react-native-bleng'
import type {
  BlengAdapterState,
  BlengOperation,
  BlengScanOptions,
} from '@blengine/react-native-bleng'

const adapterState: BlengAdapterState = 'poweredOn'
const scanOptions: BlengScanOptions = { serviceUuids: [], allowDuplicates: false }

function describe(value: unknown): string {
  if (isBlengTimeout(value)) return 'timeout'
  return isBlengError(value) ? failureReason(value) : 'not a failure'
}

export const smoke = {
  adapterState,
  scanOptions,
  createBlengCentral,
  run,
  describe,
}
export type OperationSmoke = BlengOperation<Uint8Array>
