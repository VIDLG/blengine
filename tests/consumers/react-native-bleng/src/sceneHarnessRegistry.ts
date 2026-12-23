import { useEffect, useRef } from 'react'

export interface HarnessNode {
  text?: () => string
  disabled?: () => boolean
  press?: () => void
  setText?: (value: string) => void
}

const nodes = new Map<string, HarnessNode>()
let resetHandler: (() => void) | undefined
let currentEpoch = 0
let epochWaiters: Array<{ target: number; resolve: () => void }> = []
const pendingCentralCloses = new Set<Promise<void>>()

export function trackPendingCentralClose(closing: Promise<void>): void {
  const settled = closing.catch(() => {})
  pendingCentralCloses.add(settled)
  void settled.finally(() => {
    pendingCentralCloses.delete(settled)
  })
}

async function awaitPendingCentralCloses(timeoutMs: number): Promise<void> {
  if (pendingCentralCloses.size === 0) return
  let timer: ReturnType<typeof setTimeout> | undefined
  try {
    await Promise.race([
      Promise.allSettled(Array.from(pendingCentralCloses)),
      new Promise<void>(resolve => {
        timer = setTimeout(resolve, timeoutMs)
      }),
    ])
  } finally {
    if (timer !== undefined) clearTimeout(timer)
  }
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

export function clearHarnessRegistry(): void {
  nodes.clear()
}

export function setHarnessResetHandler(handler: (() => void) | undefined): void {
  resetHandler = handler
}

export function notifyHarnessEpochMounted(epoch: number): void {
  currentEpoch = epoch
  const remaining: typeof epochWaiters = []
  for (const waiter of epochWaiters) {
    if (epoch >= waiter.target) {
      waiter.resolve()
    } else {
      remaining.push(waiter)
    }
  }
  epochWaiters = remaining
}

export async function resetHarnessSurface(timeoutMs = 5_000): Promise<boolean> {
  if (!resetHandler) return false
  const targetEpoch = currentEpoch + 1
  const committed = new Promise<void>(resolve => {
    const timer = setTimeout(resolve, timeoutMs)
    epochWaiters.push({
      target: targetEpoch,
      resolve: () => {
        clearTimeout(timer)
        resolve()
      },
    })
  })
  resetHandler()
  await committed
  await awaitPendingCentralCloses(timeoutMs)
  return true
}

/**
 * Registers a live map of testID -> HarnessNode for the current commit and
 * removes keys that become undefined or when the owning component unmounts.
 */
export function useHarnessNodes(entries: Record<string, HarnessNode | undefined>): void {
  const ownedRef = useRef<Map<string, HarnessNode>>(new Map())

  useEffect(() => {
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
