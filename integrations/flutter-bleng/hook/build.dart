import 'dart:io';

import 'package:code_assets/code_assets.dart';
import 'package:hooks/hooks.dart';

/// Dart Native Assets build hook for `flutter_bleng`.
///
/// Maps `package:flutter_bleng/uniffi:bleng_ffi` to the single precompiled
/// `crates/bleng-ffi` image on every supported platform without requiring a
/// Rust toolchain on integrator machines:
///
/// - **Android:** resolved at runtime via `DynamicLoadingSystem('libbleng_ffi.so')`
///   from the `dev.blengine:bleng` AAR packaged by Gradle.
/// - **iOS:** resolved in-process via `LookupInProcess()` from the statically
///   linked `BlengFfiNative.xcframework` declared by `ios/flutter_bleng/Package.swift`.
/// - **macOS:** bundles `BLENG_MACOS_DYLIB` (or a local monorepo / vendored
///   `libbleng_ffi.dylib`) when present, and otherwise falls back to
///   `LookupInProcess()` for statically linked builds.
void main(List<String> args) async {
  await build(args, (input, output) async {
    if (!input.config.buildCodeAssets) {
      return;
    }

    final targetOS = input.config.code.targetOS;
    const assetName = 'uniffi:bleng_ffi';

    if (targetOS == OS.android) {
      output.assets.code.add(
        CodeAsset(
          package: input.packageName,
          name: assetName,
          linkMode: DynamicLoadingSystem(Uri.file('libbleng_ffi.so')),
        ),
      );
      return;
    }

    if (targetOS == OS.iOS) {
      output.assets.code.add(
        CodeAsset(
          package: input.packageName,
          name: assetName,
          linkMode: LookupInProcess(),
        ),
      );
      return;
    }

    if (targetOS == OS.macOS) {
      final dylib = _resolveMacOsDylib(input.packageRoot);
      if (dylib != null) {
        output.dependencies.add(dylib.uri);
        output.assets.code.add(
          CodeAsset(
            package: input.packageName,
            name: assetName,
            linkMode: DynamicLoadingBundled(),
            file: dylib.uri,
          ),
        );
      } else {
        output.assets.code.add(
          CodeAsset(
            package: input.packageName,
            name: assetName,
            linkMode: LookupInProcess(),
          ),
        );
      }
      return;
    }

    final overridePath = Platform.environment['BLENG_FFI_LIBRARY_PATH'];
    if (overridePath != null && overridePath.isNotEmpty) {
      final file = File(overridePath);
      if (file.existsSync()) {
        output.dependencies.add(file.uri);
        output.assets.code.add(
          CodeAsset(
            package: input.packageName,
            name: assetName,
            linkMode: DynamicLoadingBundled(),
            file: file.uri,
          ),
        );
        return;
      }
    }

    output.assets.code.add(
      CodeAsset(
        package: input.packageName,
        name: assetName,
        linkMode: LookupInProcess(),
      ),
    );
  });
}

File? _resolveMacOsDylib(Uri packageRoot) {
  final envOverride =
      Platform.environment['BLENG_MACOS_DYLIB'] ??
      Platform.environment['BLENG_FFI_LIBRARY_PATH'];
  if (envOverride != null && envOverride.isNotEmpty) {
    final file = File(envOverride);
    if (!file.existsSync()) {
      throw StateError(
        'BLENG_MACOS_DYLIB / BLENG_FFI_LIBRARY_PATH does not exist: $envOverride',
      );
    }
    return file;
  }

  // Never fall back to `.work/cargo-target/debug/libbleng_ffi.dylib`, which is the plain
  // metadata-only host build without `--features native-apple-owner`.
  final candidates = <Uri>[
    packageRoot.resolve('macos/Frameworks/libbleng_ffi.dylib'),
    packageRoot.resolve('../../.work/cargo-target/apple/release/libbleng_ffi.dylib'),
    packageRoot.resolve('../../.work/cargo-target/apple/debug/libbleng_ffi.dylib'),
  ];
  for (final uri in candidates) {
    final file = File.fromUri(uri);
    if (file.existsSync()) {
      return file;
    }
  }
  return null;
}
