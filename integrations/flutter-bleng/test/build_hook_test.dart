import 'dart:io';

import 'package:code_assets/code_assets.dart';
import 'package:flutter_test/flutter_test.dart';

import '../hook/build.dart' as hook;

void main() {
  Future<void> checkAsset(
    OS os,
    Map<String, String> environment,
    LinkMode mode, {
    Uri? file,
  }) => testCodeBuildHook(
    targetOS: os,
    targetArchitecture: Architecture.arm64,
    mainMethod: (args) => hook.buildAssets(args, environment),
    check: (input, output) {
      final asset = output.assets.code.single;
      expect(asset.id, 'package:flutter_bleng/uniffi:bleng_ffi');
      expect(asset.linkMode, mode);
      expect(asset.file, file);
      if (file != null) expect(output.dependencies, contains(file));
    },
  );

  test('Apple SwiftPM apps resolve a single in-process asset', () async {
    await checkAsset(OS.macOS, const {}, LookupInProcess());
    await checkAsset(OS.macOS, const {
      'XCODE_VERSION_ACTUAL': '2600',
      'BLENG_MACOS_DYLIB': 'ignored',
      'BLENG_FFI_LIBRARY_PATH': 'ignored',
    }, LookupInProcess());
    await checkAsset(OS.iOS, const {
      'BLENG_FFI_LIBRARY_PATH': 'ignored',
    }, LookupInProcess());
  });

  test('standalone macOS uses only the explicitly selected dylib', () async {
    final directory = await Directory.systemTemp.createTemp();
    addTearDown(() => directory.delete(recursive: true));
    final dylib = await File.fromUri(
      directory.uri.resolve('dev.dylib'),
    ).create();
    await checkAsset(
      OS.macOS,
      {'BLENG_MACOS_DYLIB': dylib.path, 'BLENG_FFI_LIBRARY_PATH': 'ignored'},
      DynamicLoadingBundled(),
      file: dylib.uri,
    );
    await checkAsset(
      OS.macOS,
      {'BLENG_FFI_LIBRARY_PATH': dylib.path},
      DynamicLoadingBundled(),
      file: dylib.uri,
    );
    await checkAsset(
      OS.macOS,
      {'BLENG_MACOS_DYLIB': '', 'BLENG_FFI_LIBRARY_PATH': dylib.path},
      DynamicLoadingBundled(),
      file: dylib.uri,
    );
    await checkAsset(OS.macOS, {
      'BLENG_MACOS_SMOKE': '1',
      'BLENG_MACOS_DYLIB': dylib.path,
    }, LookupInProcess());
  });

  test('missing explicit dylib fails instead of switching images', () async {
    await expectLater(
      checkAsset(OS.macOS, const {
        'BLENG_MACOS_DYLIB': '/missing/bleng.dylib',
      }, LookupInProcess()),
      throwsStateError,
    );
    await expectLater(
      checkAsset(OS.linux, const {
        'BLENG_FFI_LIBRARY_PATH': '/missing/libbleng_ffi.so',
      }, LookupInProcess()),
      throwsStateError,
    );
  });
}
