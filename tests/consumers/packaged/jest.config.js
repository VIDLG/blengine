// A downstream consumer's jest setup, and the two facts worth copying into an App:
//
// 1. the packed packages ship TypeScript *source*, so `@blengine` must pass the transform —
//    without it jest dies on the first `export type` (a real integrator problem);
// 2. under pnpm every package lives in `node_modules/.pnpm/<hash>/node_modules/<name>`, so the
//    allowlist has to name both layouts or it silently matches nothing.
//
// `@swc/jest` is used instead of the React Native jest preset on purpose: this lane proves the
// *packed artifact* loads and behaves, not that React Native renders. The preset's ESM polyfill
// setup is about the RN runtime, which is stubbed here (see `src/native/`).
module.exports = {
  testEnvironment: 'node',
  testMatch: ['<rootDir>/src/**/*.test.ts'],
  transform: {
    '^.+\\.(t|j)sx?$': ['@swc/jest', { jsc: { target: 'es2022' } }],
  },
  transformIgnorePatterns: [
    'node_modules/(?!(?:\\.pnpm/[^/]+/node_modules/)?(?:@blengine)/)',
  ],
  moduleNameMapper: {
    // There is no native binary and no Tauri runtime here; exactly these three modules are
    // stubbed. Everything else under test is the installed tarball.
    '^react-native$': '<rootDir>/src/native/react-native.mock.ts',
    '^react-native-nitro-modules$': '<rootDir>/src/native/nitro.mock.ts',
    '^@tauri-apps/api/(core|event)$': '<rootDir>/src/native/tauri-api.mock.ts',
  },
};
