import type { BlengReceipt } from '../../specs/BlengFailure'
import type {
  BlengBondSubmission,
  BlengConnection,
  BlengConnectionNext,
  BlengConnectionPriority,
  BlengDisconnect,
  BlengDisconnectSubmission,
  BlengGattCacheRefreshSubmission,
  BlengPrioritySubmission,
} from '../../specs/BlengConnection'
import type {
  BlengGattDiscoverySubmission,
  BlengMtuSubmission,
  BlengRssiSubmission,
} from '../../specs/BlengGatt'
import { ConnectionPriority } from '../generated/bleng_core'
import type {
  CentralConnectionLike,
  CentralDisconnectLike,
} from '../generated/bleng_ffi'
import {
  toCancelReceipt,
  toConnectionEnd,
  toFfiFailure,
} from './errors'
import { FacadeObject } from './facadeObject'
import {
  wrapBond,
  wrapGattCacheRefresh,
  wrapGattDiscovery,
  wrapMtu,
  wrapPriority,
  wrapRssi,
} from './gatt'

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

export interface FacadeConnection extends BlengConnection {
  /** Identity of this exact owner-scoped capability, never a device address. */
  sameConnection(other: FacadeConnection): boolean
}

export function wrapConnection(
  connection: CentralConnectionLike,
  isOwnerAvailable: () => boolean = () => true,
): FacadeConnection {
  return new CentralConnectionFacade(connection, isOwnerAvailable)
}

class CentralConnectionFacade extends FacadeObject implements FacadeConnection {
  readonly name = 'BlengConnection'

  constructor(
    private readonly connection: CentralConnectionLike,
    private readonly isOwnerAvailable: () => boolean = () => true,
  ) {
    super()
  }

  localName(): string | undefined {
    try {
      return this.connection.localName()
    } catch {
      return undefined
    }
  }

  isConnected(): boolean {
    try {
      return this.connection.isConnected()
    } catch {
      return false
    }
  }

  async awaitEnd(timeoutMs: number): Promise<BlengConnectionNext> {
    try {
      return { ended: toConnectionEnd(await this.connection.awaitEnd(timeoutMs)) }
    } catch (error) {
      return { failure: toFfiFailure(error, CONNECTION_BRIDGE_MESSAGE) }
    }
  }

  sameConnection(other: FacadeConnection): boolean {
    return (
      other instanceof CentralConnectionFacade
      && this.connection.sameConnection(other.connection)
    )
  }

  beginDisconnect(): BlengDisconnectSubmission {
    try {
      return { disconnect: new CentralDisconnectFacade(this.connection.beginDisconnect()) }
    } catch (error) {
      return { failure: toFfiFailure(error, CONNECTION_BRIDGE_MESSAGE) }
    }
  }

  beginDiscoverGatt(): BlengGattDiscoverySubmission {
    try {
      return {
        discovery: wrapGattDiscovery(this.connection.beginDiscoverGatt(), this.isOwnerAvailable),
      }
    } catch (error) {
      return { failure: toFfiFailure(error, CONNECTION_BRIDGE_MESSAGE) }
    }
  }

  beginReadRssi(): BlengRssiSubmission {
    try {
      return { rssi: wrapRssi(this.connection.beginReadRssi()) }
    } catch (error) {
      return { failure: toFfiFailure(error, CONNECTION_BRIDGE_MESSAGE) }
    }
  }

  beginQueryMtu(): BlengMtuSubmission {
    try {
      return { mtu: wrapMtu(this.connection.beginQueryMtu()) }
    } catch (error) {
      return { failure: toFfiFailure(error, CONNECTION_BRIDGE_MESSAGE) }
    }
  }

  beginRequestMtu(mtu: number): BlengMtuSubmission {
    try {
      return { mtu: wrapMtu(this.connection.beginRequestMtu(mtu)) }
    } catch (error) {
      return { failure: toFfiFailure(error, CONNECTION_BRIDGE_MESSAGE) }
    }
  }

  beginSetConnectionPriority(priority: BlengConnectionPriority): BlengPrioritySubmission {
    try {
      return {
        priority: wrapPriority(
          this.connection.beginSetConnectionPriority(connectionPriorityOf(priority)),
        ),
      }
    } catch (error) {
      return { failure: toFfiFailure(error, CONNECTION_BRIDGE_MESSAGE) }
    }
  }

  beginGattCacheRefresh(): BlengGattCacheRefreshSubmission {
    try {
      return { refresh: wrapGattCacheRefresh(this.connection.beginRefreshGattCache()) }
    } catch (error) {
      return { failure: toFfiFailure(error, CONNECTION_BRIDGE_MESSAGE) }
    }
  }

  beginBond(pin?: string): BlengBondSubmission {
    try {
      return { bond: wrapBond(this.connection.beginCreateBond(pin)) }
    } catch (error) {
      return { failure: toFfiFailure(error, CONNECTION_BRIDGE_MESSAGE) }
    }
  }

  beginRemoveBond(): BlengBondSubmission {
    try {
      return { bond: wrapBond(this.connection.beginRemoveBond()) }
    } catch (error) {
      return { failure: toFfiFailure(error, CONNECTION_BRIDGE_MESSAGE) }
    }
  }
}

class CentralDisconnectFacade extends FacadeObject implements BlengDisconnect {
  readonly name = 'BlengDisconnect'

  constructor(private readonly disconnect: CentralDisconnectLike) {
    super()
  }

  async wait(timeoutMs: number): Promise<BlengReceipt> {
    try {
      await this.disconnect.wait(timeoutMs)
      return {}
    } catch (error) {
      return { failure: toFfiFailure(error, CONNECTION_BRIDGE_MESSAGE) }
    }
  }

  async cancel(): Promise<BlengReceipt> {
    try {
      return toCancelReceipt(await this.disconnect.cancel())
    } catch (error) {
      return { failure: toFfiFailure(error, CONNECTION_BRIDGE_MESSAGE) }
    }
  }
}
