// Borrow the locked Jest toolchain only. Do not use a mobile preset or installed tarballs.
// The separate packaged consumer keeps its own artifact-only Jest configuration.
module.exports = {
  rootDir: '../../tests/consumers/react-native-bleng',
  roots: ['<rootDir>/../packaged/src'],
  testEnvironment: 'node',
  testMatch: ['**/tauri*.test.ts'],
  transform: {
    '^.+\\.ts$': ['babel-jest', {
      babelrc: false,
      configFile: false,
      plugins: ['@babel/plugin-transform-typescript', '@babel/plugin-transform-modules-commonjs'],
    }],
  },
  moduleNameMapper: {
    '^@blengine/tauri/commands$': '<rootDir>/../../../integrations/tauri-plugin-bleng/guest-js/commands.ts',
    '^@blengine/tauri$': '<rootDir>/../../../integrations/tauri-plugin-bleng/guest-js/index.ts',
    '^@tauri-apps/api/core$': '<rootDir>/../packaged/src/native/tauri-api.mock.ts',
  },
}
