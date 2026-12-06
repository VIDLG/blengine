import type { BlengReceipt } from '../../specs/BlengFailure'
import type { BlengPeripheral } from '../../specs/BlengScan'
import type {
  BlengConnect,
  BlengConnectResult,
  BlengConnectSubmission,
} from '../../specs/BlengConnection'
import type {
  CentralConnectLike,
  CentralPeripheralLike,
} from '../generated/bleng_ffi'
import { wrapConnection } from './connection'
import { toCancelReceipt, toFfiFailure } from './errors'
import { FacadeObject } from './facadeObject'

const CONNECTION_BRIDGE_MESSAGE = 'Native connection bridge failed.'

/** Wrap one advertisement's generated peripheral. */
export function wrapPeripheral(
  peripheral: CentralPeripheralLike,
  isOwnerAvailable: () => boolean = () => true,
): BlengPeripheral {
  return new CentralPeripheralFacade(peripheral, isOwnerAvailable)
}

class CentralPeripheralFacade extends FacadeObject implements BlengPeripheral {
  readonly name = 'CentralPeripheral'

  constructor(
    private readonly peripheral: CentralPeripheralLike,
    private readonly isOwnerAvailable: () => boolean = () => true,
  ) {
    super()
  }

  key(): string {
    try {
      return this.peripheral.key()
    } catch {
      return ''
    }
  }

  localName(): string | undefined {
    try {
      return this.peripheral.localName()
    } catch {
      return undefined
    }
  }

  beginConnect(): BlengConnectSubmission {
    return this.submit(false)
  }

  beginAutoConnect(): BlengConnectSubmission {
    return this.submit(true)
  }

  private submit(autoConnect: boolean): BlengConnectSubmission {
    try {
      return {
        connect: new CentralConnectFacade(
          this.peripheral.beginConnect(autoConnect),
          this.isOwnerAvailable,
        ),
      }
    } catch (error) {
      return { failure: toFfiFailure(error, CONNECTION_BRIDGE_MESSAGE) }
    }
  }
}

class CentralConnectFacade extends FacadeObject implements BlengConnect {
  readonly name = 'BlengConnect'

  constructor(
    private readonly connect: CentralConnectLike,
    private readonly isOwnerAvailable: () => boolean = () => true,
  ) {
    super()
  }

  async wait(timeoutMs: number): Promise<BlengConnectResult> {
    try {
      const connection = await this.connect.wait(timeoutMs)
      return { connection: wrapConnection(connection, this.isOwnerAvailable) }
    } catch (error) {
      return { failure: toFfiFailure(error, CONNECTION_BRIDGE_MESSAGE) }
    }
  }

  async cancel(): Promise<BlengReceipt> {
    try {
      return toCancelReceipt(await this.connect.cancel())
    } catch (error) {
      return { failure: toFfiFailure(error, CONNECTION_BRIDGE_MESSAGE) }
    }
  }
}
