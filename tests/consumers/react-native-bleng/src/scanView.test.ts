import {
  advertisementView, connectedLinkPatch, emptyScanView, initialScanActivity, inventoryPendingPatch,
  inventoryResultPatch, linkEndedView, notificationView, ownerClosedView, scanDisplayFacts,
  scanEndPatch, scanPullFailure, workbenchRunStatus,
} from '@blengine/scene-contract'

it('separates link end, owner retirement and a new connection without reusing pending claims', () => {
  const live = {
    ...emptyScanView<object, 'requested' | 'unrequested'>(),
    ...connectedLinkPatch(false),
    gatt: {}, gattPhase: 'ready' as const, notifyPhase: 'subscribed' as const,
    mtuPhase: 'done' as const, mtuValue: '100/80', phyPhase: 'pending' as const,
    bondPhase: 'creating' as const, deviceQueryPhase: 'pending' as const, retained: true,
    error: 'earlier failure',
  }
  const ended = linkEndedView(live, 'unrequested', true)
  expect(ended).toMatchObject({
    link: 'disconnected', linkEnd: 'unrequested', gatt: undefined, notifyPhase: 'ended',
    phyPhase: 'none', bondPhase: 'none', deviceQueryPhase: 'pending', error: 'earlier failure',
    mtuPhase: 'done', mtuValue: '100/80',
  })
  expect(ownerClosedView(ended, true)).toMatchObject({
    phase: 'ownerClosed', retained: false, link: 'disconnected', linkEnd: 'unrequested',
    notifyPhase: 'ended', deviceQueryPhase: 'none',
  })
  expect(ownerClosedView(live, true)).toMatchObject({ link: 'none', linkEnd: 'none', notifyPhase: 'none' })
  expect({ ...ended, ...connectedLinkPatch(true) }).toMatchObject({
    autoPhase: 'done', link: 'connected', linkEnd: 'none', notifyPhase: 'none', mtuValue: undefined,
  })
  expect(live.gatt).toBeDefined()
})

it('retires inventory lookup data on a new query, including a query made before scanning', () => {
  const inventory = inventoryResultPatch([
    { key: 'one', platformId: null }, { key: 'two', platformId: 'platform' },
  ], 'two')
  expect(inventory).toMatchObject({ deviceCount: 2, devicePeer: true, devicePlatforms: { two: 'platform' } })
  expect(inventoryResultPatch([], undefined).devicePeer).toBeUndefined()
  const pending = { ...emptyScanView(), ...inventory, ...inventoryPendingPatch('bonded') }
  expect(pending).toMatchObject({
    deviceKind: 'bonded', deviceKeys: undefined, devicePlatforms: undefined, devicePeer: undefined,
    deviceQueryPhase: 'pending', platformAdoptMatches: undefined,
  })
  expect(ownerClosedView(pending, false)).toMatchObject({ phase: 'idle', deviceQueryPhase: 'none' })
})

it('keeps observation timeout, stop, owner retirement and failed end distinct', () => {
  expect(scanPullFailure('running', false, true, 'quiet').phase).toBe('running')
  expect(scanPullFailure('running', true, true, 'quiet').phase).toBe('stopPending')
  expect(scanEndPatch('requested')).toMatchObject({ phase: 'stopped', retained: false })
  expect(scanEndPatch('ownerClosed').phase).toBe('ownerClosed')
  expect(scanEndPatch('failed')).toMatchObject({ phase: 'failed', error: expect.stringContaining('no failure details') })
})

it('bounds samples separately from totals and reports the same facts to the machine surface', () => {
  let view = emptyScanView()
  for (let n = 0; n < 10; n++) {
    view = advertisementView(view, String(n))
    view = notificationView(view, String(n), false)
  }
  expect(view.samples).toEqual(['2', '3', '4', '5', '6', '7', '8', '9'])
  expect(view.notifySamples).toEqual(view.samples)
  expect(view.notifyPhase).toBe('none')
  const facts = scanDisplayFacts({ uuids: [] }, { status: 'none', matches: 0 }, {
    ...initialScanActivity('scan'), readTotal: 5, descriptorReadTotal: 3,
  }, 1)
  const status = workbenchRunStatus('started', 'Current run', {
    ...facts, view: { ...view, error: 'link/refused: failed', notifyError: 'other/error: failed' },
    timeoutText: '5000', filterText: '', gattTarget: '',
  })
  expect(status).toContain('scanTotal=10;notifyTotal=10')
  expect(status).toContain('gattReads=1;')
  expect(status).toContain('gattReadTotal=5;')
  expect(status).toContain('descriptorReadTotal=3;')
  expect(status).toContain('failure=link/refused')
})
