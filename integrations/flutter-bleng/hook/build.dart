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
/// - **iOS and macOS:** SwiftPM links `BlengFfiNative.xcframework` statically.
///   Only standalone macOS development processes may supply a dylib explicitly.
String? _nonEmptyEnv(Map<String, String> environment, String key) {
  final value = environment[key];
  return (value != null && value.isNotEmpty) ? value : null;
}

Future<void> main(List<String> args) => buildAssets(args, Platform.environment);

Future<void> buildAssets(
  List<String> args,
  Map<String, String> environment,
) async {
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

    // Xcode hosts already link the static image, even if a runner forwards
    // developer overrides. The smoke test loads its own image in flutter_tester.
    final overridePath = switch (targetOS) {
      OS.iOS => null,
      OS.macOS
          when environment.containsKey('XCODE_VERSION_ACTUAL') ||
              environment['BLENG_MACOS_SMOKE'] == '1' =>
        null,
      OS.macOS =>
        _nonEmptyEnv(environment, 'BLENG_MACOS_DYLIB') ??
            _nonEmptyEnv(environment, 'BLENG_FFI_LIBRARY_PATH'),
      _ => _nonEmptyEnv(environment, 'BLENG_FFI_LIBRARY_PATH'),
    };
    if (overridePath != null && overridePath.isNotEmpty) {
      final file = File(overridePath).absolute;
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
      if (targetOS == OS.macOS) {
        throw StateError('macOS FFI override does not exist: $overridePath');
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
