// A downstream Tauri program, compiled against the *installed tarball*: the command list, one
// command, the failure shape a window branches on, and the wire types the guest re-exports from
// `@blengine/bleng-protocol` — which the install resolved from `dist/`, not from the checkout.
import { COMMANDS, PLUGIN_NAME, initialize, isFailure } from '@blengine/tauri-bleng'
import type { Failure, ScanFiltersInput } from '@blengine/tauri-bleng'

const filters: ScanFiltersInput = { service_uuids: [], allow_duplicates: false }
const failure: Failure = {
  domain: 'operation',
  code: 'bleng.operation.pull_busy',
  message: 'another pull is outstanding',
}

export const smoke = { COMMANDS, PLUGIN_NAME, initialize, isFailure, filters, failure }
