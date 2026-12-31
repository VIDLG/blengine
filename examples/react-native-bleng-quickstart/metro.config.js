const path = require('node:path')
const { getDefaultConfig, mergeConfig } = require('@react-native/metro-config')

// The package ships source, so this app bundles it: its bare imports resolve through this host
// (its own node_modules is blocklisted), which is why every one of them is listed here.
const moduleRoot = path.resolve(__dirname, '../../integrations/react-native-bleng')
const workbenchRoot = path.resolve(__dirname, '../../frontends/workbench-ui')
const hostNodeModules = path.resolve(__dirname, 'node_modules')

module.exports = mergeConfig(getDefaultConfig(__dirname), {
  watchFolders: [moduleRoot, workbenchRoot],
  resolver: {
    blockList: [moduleRoot, workbenchRoot].map(root => new RegExp(`${root}/node_modules/.*`)),
    extraNodeModules: {
      '@blengine/react-native-bleng': moduleRoot,
      '@babel/runtime': path.join(hostNodeModules, '@babel/runtime'),
      react: path.join(hostNodeModules, 'react'),
      'react-native': path.join(hostNodeModules, 'react-native'),
      'react-strict-dom': path.join(hostNodeModules, 'react-strict-dom'),
      // Generated ubrn bindings import this runtime.
      '@ubjs/core': path.join(hostNodeModules, '@ubjs', 'core'),
    },
  },
})
