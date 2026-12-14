import type {
  BlengBond,
  BlengConnection,
  BlengConnectionPriority,
} from '../types/BlengConnection'
import type { BlengEnd } from '../types/BlengEnd'
import type { BlengGattSession, BlengMtuInfo } from '../types/BlengGatt'
import type { BlengOperation } from '../types/BlengOperation'
import { ConnectionPriority } from '../generated/bleng_core'
import type { CentralConnectionLike } from '../generated/bleng_ffi'
import { BlengOperationError } from '../operation'
import { validateMtu } from '../shared-js'
import { resolveTimeoutMs, toConnectionEnd, toFfiFailure } from './errors'
import {
  wrapBond,
  wrapGattCacheRefresh,
  wrapGattDiscovery,
  wrapMtu,
  wrapPriority,
  wrapRssi,
} from './gatt'
import { wrapOperation } from './operation'

const CONNECTION_BRIDGE_MESSAGE = 'Native connection bridge failed.'

function connectionPriorityOf(priority: BlengConnectionPriority): ConnectionPriority {
  switch (priority) {
    case 'balanced':
      return ConnectionPriority.Balanced
    case 'high':
      return ConnectionPriority.High
    case 'lowPower':
      return ConnectionPriority.LowPower
  }
}

export function wrapConnection(
  connection: CentralConnectionLike,
  isOwnerAvailable: () => boolean = () => true,
): BlengConnection {
  return new CentralConnectionFacade(connection, isOwnerAvailable)
}

class CentralConnectionFacade implements BlengConnection {
  constructor(
    private readonly connection: CentralConnectionLike,
    private readonly isOwnerAvailable: () => boolean = () => true,
  ) {}

  get localName(): string | undefined {
    try {
      return this.connection.localName()
    } catch {
      return undefined
    }
  }

  get isConnected(): boolean {
    try {
      return this.connection.isConnected()
    } catch {
      return false
    }
  }

  async awaitEnd(timeoutMs?: number): Promise<BlengEnd> {
    const budget = resolveTimeoutMs(timeoutMs)
    try {
      return toConnectionEnd(await this.connection.awaitEnd(budget))
    } catch (error) {
      throw new BlengOperationError(toFfiFailure(error, CONNECTION_BRIDGE_MESSAGE))
    }
  }

  sameConnection(other: BlengConnection): boolean {
    if (other instanceof CentralConnectionFacade) {
      try {
        return this.connection.sameConnection(other.connection)
      } catch {
        return false
      }
    }
    return other === this
  }

  beginDisconnect(): BlengOperation<void> {
    try {
      return wrapOperation(
        this.connection.beginDisconnect(),
        CONNECTION_BRIDGE_MESSAGE,
        () => undefined,
      )
    } catch (error) {
      throw new BlengOperationError(toFfiFailure(error, CONNECTION_BRIDGE_MESSAGE))
    }
  }

  beginDiscoverGatt(): BlengOperation<BlengGattSession> {
    try {
      return wrapGattDiscovery(this.connection.beginDiscoverGatt(), this.isOwnerAvailable)
    } catch (error) {
      throw new BlengOperationError(toFfiFailure(error, CONNECTION_BRIDGE_MESSAGE))
    }
  }

  beginReadRssi(): BlengOperation<number> {
    try {
      return wrapRssi(this.connection.beginReadRssi())
    } catch (error) {
      throw new BlengOperationError(toFfiFailure(error, CONNECTION_BRIDGE_MESSAGE))
    }
  }

  beginQueryMtu(): BlengOperation<BlengMtuInfo> {
    try {
      return wrapMtu(this.connection.beginQueryMtu())
    } catch (error) {
      throw new BlengOperationError(toFfiFailure(error, CONNECTION_BRIDGE_MESSAGE))
    }
  }

  beginRequestMtu(mtu: number): BlengOperation<BlengMtuInfo> {
    // Validate before the bridge narrows the JS number to a UInt16.
    validateMtu(mtu, BlengOperationError)
    try {
      return wrapMtu(this.connection.beginRequestMtu(mtu))
    } catch (error) {
      throw new BlengOperationError(toFfiFailure(error, CONNECTION_BRIDGE_MESSAGE))
    }
  }

  beginSetConnectionPriority(priority: BlengConnectionPriority): BlengOperation<void> {
    try {
      return wrapPriority(
        this.connection.beginSetConnectionPriority(connectionPriorityOf(priority)),
      )
    } catch (error) {
      throw new BlengOperationError(toFfiFailure(error, CONNECTION_BRIDGE_MESSAGE))
    }
  }

  beginGattCacheRefresh(): BlengOperation<void> {
    try {
      return wrapGattCacheRefresh(this.connection.beginRefreshGattCache())
    } catch (error) {
      throw new BlengOperationError(toFfiFailure(error, CONNECTION_BRIDGE_MESSAGE))
    }
  }

  beginBond(pin?: string): BlengBond {
    try {
      return wrapBond(this.connection.beginCreateBond(pin))
    } catch (error) {
      throw new BlengOperationError(toFfiFailure(error, CONNECTION_BRIDGE_MESSAGE))
    }
  }

  beginRemoveBond(): BlengBond {
    try {
      return wrapBond(this.connection.beginRemoveBond())
    } catch (error) {
      throw new BlengOperationError(toFfiFailure(error, CONNECTION_BRIDGE_MESSAGE))
    }
  }
}
