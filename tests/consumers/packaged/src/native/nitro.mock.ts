// The Nitro bridge registers a TurboModule on import and needs a native binary. This stub is the
// only reason a packed RN package can be *loaded* in this lane; the module under test is the
// JavaScript above the bridge, which is what a packaging defect would break.
export const NitroModules = {
  createHybridObject: (name: string) => {
    throw new Error(`NitroModules.createHybridObject(${name}) has no native module in jest`)
  },
}
