module.exports = {
  preset: '@react-native/jest-preset',
  // The package's ubrn facade has pure-JS unit tests (pointer handling, projection, lifecycle).
  // They need this host's Babel config and installed toolchain, so they run here instead of
  // requiring a second Node install inside the package.
  roots: ['<rootDir>/src', '<rootDir>/../../../integrations/react-native-bleng/tests'],
  // `e2e/` is a device suite, not a component test: keep the host pattern scoped to `src/`. The
  // second pattern is the package's ubrn facade, which lives outside this root by design.
  testMatch: [
    '<rootDir>/src/**/*.test.[jt]s?(x)',
    '<rootDir>/../../../integrations/react-native-bleng/tests/**/*.test.[jt]s?(x)',
  ],
  setupFilesAfterEnv: ['<rootDir>/jest.setup.js'],
  transformIgnorePatterns: [
    'node_modules/(?!((jest-)?react-native|@react-native(-community)?|react-native-safe-area-context)/)',
  ],
  moduleNameMapper: {
    '^react$': '<rootDir>/node_modules/react',
    '^react/(.*)$': '<rootDir>/node_modules/react/$1',
    '^@blengine/react-native-bleng$': '<rootDir>/../../../integrations/react-native-bleng/src/index.ts',
    '^@blengine/scene-contract$': '<rootDir>/../../../frontends/scene-contract/index.ts',
  },
};
