// A downstream consumer's jest setup, proving the precompiled ESM `dist/` tarballs load and run:
//
// 1. the packed `@blengine/*` packages ship precompiled ESM JavaScript + `.d.ts` declarations,
//    so Jest (running in CJS mode) transforms `@blengine/*` ESM imports via `@swc/jest`;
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
    // There is no native binary and no Tauri runtime here; exactly these two modules are
    // stubbed. Everything else under test is the installed tarball.
    '^react-native$': '<rootDir>/src/native/react-native.mock.ts',
    '^@tauri-apps/api/(core|event)$': '<rootDir>/src/native/tauri-api.mock.ts',
  },
};
