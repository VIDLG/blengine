import type { BlengConnection } from '../types/BlengConnection'
import type { BlengOperation } from '../types/BlengOperation'
import type { BlengPeripheral } from '../types/BlengScan'
import type { CentralPeripheralLike } from '../generated/bleng_ffi'
import { BlengOperationError } from '../operation'
import { wrapConnection } from './connection'
import { toFfiFailure } from './errors'
import { wrapOperation } from './operation'

const CONNECTION_BRIDGE_MESSAGE = 'Native connection bridge failed.'

/** Wrap one advertisement's generated peripheral. */
export function wrapPeripheral(
  peripheral: CentralPeripheralLike,
  isOwnerAvailable: () => boolean = () => true,
): BlengPeripheral {
  return new CentralPeripheralFacade(peripheral, isOwnerAvailable)
}

class CentralPeripheralFacade implements BlengPeripheral {
  constructor(
    private readonly peripheral: CentralPeripheralLike,
    private readonly isOwnerAvailable: () => boolean = () => true,
  ) {}

  get key(): string {
    try {
      return this.peripheral.key()
    } catch {
      return ''
    }
  }

  get localName(): string | undefined {
    try {
      return this.peripheral.localName()
    } catch {
      return undefined
    }
  }

  samePeripheral(other: BlengPeripheral): boolean {
    if (other instanceof CentralPeripheralFacade) {
      try {
        return this.peripheral.samePeripheral(other.peripheral)
      } catch {
        return false
      }
    }
    return other === this
  }

  beginConnect(): BlengOperation<BlengConnection> {
    return this.submit(false)
  }

  beginAutoConnect(): BlengOperation<BlengConnection> {
    return this.submit(true)
  }

  private submit(autoConnect: boolean): BlengOperation<BlengConnection> {
    try {
      return wrapOperation(
        this.peripheral.beginConnect(autoConnect),
        CONNECTION_BRIDGE_MESSAGE,
        (connection) => wrapConnection(connection, this.isOwnerAvailable),
      )
    } catch (error) {
      throw new BlengOperationError(toFfiFailure(error, CONNECTION_BRIDGE_MESSAGE))
    }
  }
}
