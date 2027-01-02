module.exports = {
  preset: '@react-native/jest-preset',
  // The package's ubrn facade has pure-JS unit tests (pointer handling, projection, lifecycle).
  // They need this host's Babel config and installed toolchain, so they run here instead of
  // requiring a second Node install inside the package.
  roots: [
    '<rootDir>/src',
    '<rootDir>/../../../integrations/react-native-bleng/tests',
    '<rootDir>/../../../frontends/workbench-ui/tests',
  ],
  // Only the native workbench tests use this host. Web rendering belongs to Dashboard's Vitest.
  testMatch: [
    '<rootDir>/src/**/*.test.[jt]s?(x)',
    '<rootDir>/../../../integrations/react-native-bleng/tests/**/*.test.[jt]s?(x)',
    '<rootDir>/../../../frontends/workbench-ui/tests/**/*.native.test.tsx',
  ],
  setupFilesAfterEnv: ['<rootDir>/jest.setup.js'],
  transformIgnorePatterns: [
    'node_modules/(?!((jest-)?react-native|@react-native(-community)?|react-native-safe-area-context|react-strict-dom)/)',
  ],
  moduleNameMapper: {
    '^@babel/runtime/(.*)$': '<rootDir>/node_modules/@babel/runtime/$1',
    '^@testing-library/react-native$': '<rootDir>/node_modules/@testing-library/react-native',
    '^react$': '<rootDir>/node_modules/react',
    '^react/(.*)$': '<rootDir>/node_modules/react/$1',
    '^@blengine/react-native/react$': '<rootDir>/../../../integrations/react-native-bleng/src/provider.ts',
    '^@blengine/react-native$': '<rootDir>/../../../integrations/react-native-bleng/src/index.ts',
    '^@blengine/scene-contract$': '<rootDir>/../../../frontends/scene-contract/index.ts',
    '^@blengine/workbench-ui$': '<rootDir>/../../../frontends/workbench-ui/src/index.ts',
    '^react-strict-dom$': '<rootDir>/node_modules/react-strict-dom/dist/native/index.js',
  },
};
