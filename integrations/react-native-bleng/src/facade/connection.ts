import type {
  BlengBond,
  BlengConnection,
  BlengConnectionPriority,
} from '../types/BlengConnection'
import type { BlengEnd } from '../types/BlengEnd'
import type {
  BlengGattSession,
  BlengMtuInfo,
  BlengPhyInfo,
  BlengPhyPreference,
} from '../types/BlengGatt'
import type { BlengOperation } from '../types/BlengOperation'
import { ConnectionPriority } from '../generated/bleng_core'
import type { CentralConnectionLike } from '../generated/bleng_ffi'
import { BlengOperationError } from '../operation'
import { validateMtu, validatePhyPreference } from '../shared-js'
import { resolveTimeoutMs, toConnectionEnd, toFfiFailure } from './errors'
import {
  phyPreferenceOf,
  wrapBond,
  wrapGattCacheRefresh,
  wrapGattDiscovery,
  wrapMtu,
  wrapPhy,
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
    default:
      throw new BlengOperationError({
        domain: 'input',
        code: 'invalid_connection_priority',
        message: `invalid connection priority: ${String(priority)}`,
      })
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

  beginQueryPhy(): BlengOperation<BlengPhyInfo> {
    try {
      return wrapPhy(this.connection.beginQueryPhy())
    } catch (error) {
      throw new BlengOperationError(toFfiFailure(error, CONNECTION_BRIDGE_MESSAGE))
    }
  }

  beginRequestPhy(preference: BlengPhyPreference): BlengOperation<BlengPhyInfo> {
    validatePhyPreference(preference, BlengOperationError)
    try {
      return wrapPhy(this.connection.beginRequestPhy(phyPreferenceOf(preference)))
    } catch (error) {
      throw new BlengOperationError(toFfiFailure(error, CONNECTION_BRIDGE_MESSAGE))
    }
  }

  beginSetConnectionPriority(priority: BlengConnectionPriority): BlengOperation<void> {
    const mapped = connectionPriorityOf(priority)
    try {
      return wrapPriority(this.connection.beginSetConnectionPriority(mapped))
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
