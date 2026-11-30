// A downstream React Native program, compiled against the *installed tarball*:
// nothing here may reach into the package's source checkout, and nothing may need the
// repository's tsconfig.
import {
  createBlengCentral,
  failureReason,
  isBlengFailure,
  pendingOperation,
} from '@blengine/react-native-bleng'
import type {
  BlengAdapterState,
  BlengScanOptions,
} from '@blengine/react-native-bleng'

const adapterState: BlengAdapterState = 'poweredOn'
const scanOptions: BlengScanOptions = { serviceUuids: [], allowDuplicates: false }

function describe(value: unknown): string {
  return isBlengFailure(value) ? failureReason(value.failure) : 'not a failure'
}

export const smoke = {
  adapterState,
  scanOptions,
  createBlengCentral,
  pendingOperation,
  describe,
}
