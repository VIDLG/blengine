// A downstream Tauri program, compiled against the *installed tarball*: the command list, one
// command, the failure shape a window branches on, and the wire types the guest re-exports from
// `@blengine/bleng-core` — which the install resolved from `dist/`, not from the checkout.
import { COMMANDS, PLUGIN_NAME, initialize, isFailure } from '@blengine/tauri-bleng'
import type { Failure, ScanFiltersInput } from '@blengine/tauri-bleng'

const filters: ScanFiltersInput = { serviceUuids: [], allowDuplicates: false }
const failure: Failure = {
  domain: 'operation',
  code: 'delivery.pull_busy',
  message: 'another pull is outstanding',
}

export const smoke = { COMMANDS, PLUGIN_NAME, initialize, isFailure, filters, failure }
