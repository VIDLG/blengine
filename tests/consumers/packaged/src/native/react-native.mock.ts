// pnpm and jest resolve `react-native` from this package; the packed barrel imports
// `Platform`/`TurboModuleRegistry` at module load. Jest has no native binary, so this lane
// stubs exactly those two modules and loads everything else (the packed code) for real.
export const Platform = { OS: 'ios' }
export const TurboModuleRegistry = {
  getEnforcing: (name: string) => {
    throw new Error(`TurboModuleRegistry.getEnforcing(${name}) has no native module in jest`)
  },
}
