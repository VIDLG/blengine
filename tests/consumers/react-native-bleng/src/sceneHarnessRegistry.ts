import { useEffect, useLayoutEffect, useRef, useSyncExternalStore } from 'react'
import { isBlengError } from '@blengine/react-native-bleng'

export interface HarnessNode {
  text?: () => string
  disabled?: () => boolean
  press?: () => void
  setText?: (value: string) => void
}

const nodes = new Map<string, HarnessNode>()
let resetHandler: (() => void) | undefined
let currentEpoch = 0
let pendingEpoch: number | undefined
let mountedClose: (() => Promise<void> | undefined) | undefined
const pendingCentralCloses = new Set<Promise<void>>()
const listeners = new Set<() => void>()
// No successor epoch can prove that a previous owner was retired cleanly.
let resetFailure: string | undefined

function subscribe(listener: () => void): () => void {
  listeners.add(listener)
  return () => { listeners.delete(listener) }
}

function changed(): void {
  for (const listener of listeners) listener()
}

export function harnessResetFailure(): string | undefined {
  return resetFailure
}

export function failHarnessRetirement(detail: string): void {
  resetFailure ??= detail
  changed()
}

export function harnessOwnerAvailable(): boolean {
  return resetFailure === undefined && pendingEpoch === undefined && pendingCentralCloses.size === 0
}

export function useHarnessOwnerAvailable(): boolean {
  return useSyncExternalStore(subscribe, harnessOwnerAvailable)
}

export function closeErrorText(cause: unknown): string {
  return isBlengError(cause)
    ? `${cause.code}: ${cause.message}`
    : cause instanceof Error ? cause.message : String(cause)
}

export function trackPendingCentralClose(closing: Promise<void>): void {
  if (pendingCentralCloses.has(closing)) return
  pendingCentralCloses.add(closing)
  const finish = (failure?: string): void => {
    if (!pendingCentralCloses.delete(closing)) return
    if (failure !== undefined) failHarnessRetirement(`central close failed: ${failure}`)
    else changed()
  }
  void closing.then(() => finish(), cause => finish(closeErrorText(cause)))
  changed()
}

export function registerHarnessNode(id: string, node: HarnessNode): void {
  nodes.set(id, node)
}

export function unregisterHarnessNode(id: string): void {
  nodes.delete(id)
}

export function getHarnessNode(id: string): HarnessNode | undefined {
  return nodes.get(id)
}

/** Test isolation only. A scene reset, remount or watcher restart must never clear a failed drain. */
export function clearHarnessRegistry(): void {
  nodes.clear()
  pendingCentralCloses.clear()
  pendingEpoch = undefined
  mountedClose = undefined
  currentEpoch = 0
  resetFailure = undefined
}

export function setHarnessResetHandler(handler: (() => void) | undefined): void {
  resetHandler = handler
}

export function notifyHarnessEpochMounted(
  epoch: number, readClose?: () => Promise<void> | undefined,
): () => void {
  currentEpoch = epoch
  mountedClose = readClose
  if (pendingEpoch !== undefined && epoch >= pendingEpoch) pendingEpoch = undefined
  changed()
  return () => {
    if (mountedClose === readClose) mountedClose = undefined
  }
}

// One deadline covers both the React commit and every close registered during that commit.
export function awaitHarnessRetirement(timeoutMs = 5_000): Promise<boolean> {
  if (resetFailure !== undefined) return Promise.resolve(false)
  // A plan can join a mounted workbench without resetting it. Observe the actual receipt,
  // including a manual close that settled before this plan or tap reached the barrier.
  const closing = mountedClose?.()
  if (closing) trackPendingCentralClose(closing)
  if (harnessOwnerAvailable()) return Promise.resolve(true)
  return new Promise(resolve => {
    const unsubscribe = subscribe(() => {
      if (resetFailure === undefined && !harnessOwnerAvailable()) return
      unsubscribe()
      clearTimeout(timer)
      resolve(harnessOwnerAvailable())
    })
    const timer = setTimeout(() => {
      failHarnessRetirement(pendingCentralCloses.size > 0 ? 'central close timed out' : 'remount timed out')
    }, timeoutMs)
  })
}

export async function resetHarnessSurface(timeoutMs = 5_000): Promise<boolean> {
  if (resetFailure !== undefined) return false
  // Publish the fence before requesting React work. A second caller (including a plan
  // skipping its own reset) must not enter between the request and unmount cleanup.
  if (resetHandler && pendingEpoch === undefined) {
    pendingEpoch = currentEpoch + 1
    changed()
    try {
      resetHandler()
    } catch (cause) {
      failHarnessRetirement(`remount failed: ${closeErrorText(cause)}`)
    }
  }
  return awaitHarnessRetirement(timeoutMs)
}

/**
 * Registers a live map of testID -> HarnessNode synchronously on commit (`useLayoutEffect`)
 * so an immediate `setText` -> `tap` sequence never invokes a stale render closure, and
 * removes keys that become undefined or when the owning component unmounts.
 */
export function useHarnessNodes(entries: Record<string, HarnessNode | undefined>): void {
  const ownedRef = useRef<Map<string, HarnessNode>>(new Map())

  useLayoutEffect(() => {
    const owned = ownedRef.current
    for (const [id, prev] of Array.from(owned.entries())) {
      if (entries[id] === undefined) {
        if (nodes.get(id) === prev) nodes.delete(id)
        owned.delete(id)
      }
    }
    for (const [id, node] of Object.entries(entries)) {
      if (node !== undefined) {
        nodes.set(id, node)
        owned.set(id, node)
      }
    }
  })

  useEffect(() => {
    const owned = ownedRef.current
    return () => {
      for (const [id, prev] of owned.entries()) {
        if (nodes.get(id) === prev) nodes.delete(id)
      }
      owned.clear()
    }
  }, [])
}
