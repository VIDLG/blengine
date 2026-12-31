const path = require('node:path');
const { getDefaultConfig, mergeConfig } = require('@react-native/metro-config');

const moduleRoot = path.resolve(__dirname, '../../../integrations/react-native-bleng');
const sceneContractRoot = path.resolve(__dirname, '../../../frontends/scene-contract');
const workbenchRoot = path.resolve(__dirname, '../../../frontends/workbench-ui');
const hostNodeModules = path.resolve(__dirname, 'node_modules');

module.exports = mergeConfig(getDefaultConfig(__dirname), {
  watchFolders: [moduleRoot, sceneContractRoot, workbenchRoot],
  resolver: {
    blockList: [moduleRoot, workbenchRoot].map(root => new RegExp(`${root}/node_modules/.*`)),
    extraNodeModules: {
      '@blengine/react-native-bleng': moduleRoot,
      '@blengine/scene-contract': sceneContractRoot,
      '@blengine/workbench-ui': workbenchRoot,
      'react-strict-dom': path.join(hostNodeModules, 'react-strict-dom'),
      // The package's own node_modules is blocklisted below, so every bare import its source
      // makes resolves through this host. `@babel/runtime` belongs here because the package
      // ships source: babel's helpers for its own syntax (an Error subclass) are imported by
      // the transform, from the importing file's location.
      '@babel/runtime': path.join(hostNodeModules, '@babel/runtime'),
      react: path.join(hostNodeModules, 'react'),
      'react-native': path.join(hostNodeModules, 'react-native'),
      // Generated ubrn bindings import this runtime; the package's own node_modules is blocklisted.
      '@ubjs/core': path.join(hostNodeModules, '@ubjs', 'core'),
    },
  },
});
