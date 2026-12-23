import 'dart:ffi' as dart_ffi;
import 'dart:io' as io;

import 'package:ffi/ffi.dart';
import 'package:flutter_bleng/flutter_bleng.dart';
import 'package:flutter_bleng/src/generated/bleng_ffi.dart' as ffi;
import 'package:flutter_test/flutter_test.dart';

const String _uniffiAssetId = 'package:flutter_bleng/uniffi:bleng_ffi';

// Bind retention symbols through the exact same Native Asset ID as `Central` so macOS dyld never
// loads a second copy of `libbleng_ffi.dylib` with a separate `LIVE_CENTRALS` static table.
@dart_ffi.Native<dart_ffi.Int64 Function(dart_ffi.Uint64)>(
  symbol: 'bleng_central_retain',
  assetId: _uniffiAssetId,
)
external int _blengCentralRetain(int handle);

@dart_ffi.Native<dart_ffi.Int32 Function(dart_ffi.Int64)>(
  symbol: 'bleng_central_retire',
  assetId: _uniffiAssetId,
)
external int _blengCentralRetire(int token);

String? _nonEmptyEnv(String key) {
  final value = io.Platform.environment[key];
  return (value != null && value.isNotEmpty) ? value : null;
}

// flutter_tester has no SwiftPM plugin and hooks_runner filters BLENG_*.
// Publish this one explicit image to LookupInProcess for the lifetime of the VM.
void _loadStandaloneImage() {
  final path =
      _nonEmptyEnv('BLENG_MACOS_DYLIB') ??
      _nonEmptyEnv('BLENG_FFI_LIBRARY_PATH');
  if (path == null || path.isEmpty || !io.File(path).existsSync()) {
    throw StateError('Set BLENG_MACOS_DYLIB to the standalone test dylib.');
  }
  final process = dart_ffi.DynamicLibrary.process();
  if (process.providesSymbol('bleng_central_retain')) {
    throw StateError('A BLEngine image is already linked into this process.');
  }
  final dlopen = process
      .lookupFunction<
        dart_ffi.Pointer<dart_ffi.Void> Function(
          dart_ffi.Pointer<Utf8>,
          dart_ffi.Int32,
        ),
        dart_ffi.Pointer<dart_ffi.Void> Function(dart_ffi.Pointer<Utf8>, int)
      >('dlopen');
  const rtldNowGlobal = 0x2 | 0x8; // Darwin RTLD_NOW | RTLD_GLOBAL
  final handle = using(
    (arena) => dlopen(
      io.File(path).absolute.path.toNativeUtf8(allocator: arena),
      rtldNowGlobal,
    ),
  );
  if (handle == dart_ffi.nullptr ||
      !process.providesSymbol('bleng_central_retain')) {
    throw StateError('Cannot resolve BLEngine retention from $path');
  }
}

class _DirectMacosRetentionBridge implements BlengLifecycleBridge {
  final Map<int, int> _tokens = <int, int>{};

  @override
  Future<void> ensureReady() async {}

  @override
  Future<void> hold(int ownerId) async {
    final token = _blengCentralRetain(ownerId);
    if (token <= 0) {
      throw const BlengOperationException(
        BlengFailureInfo(
          domain: FailureDomain.lifecycle,
          code: 'lifecycle.hold_failed',
          message: 'bleng_central_retain returned invalid token',
        ),
      );
    }
    _tokens[ownerId] = token;
  }

  @override
  Future<void> retire(int? ownerId) async {
    if (ownerId == null) {
      for (final token in _tokens.values.toList()) {
        _blengCentralRetire(token);
      }
      _tokens.clear();
      return;
    }
    final token = _tokens.remove(ownerId);
    if (token != null) {
      _blengCentralRetire(token);
    }
  }
}

void main() {
  final enabled =
      io.Platform.isMacOS &&
      io.Platform.environment['BLENG_MACOS_SMOKE'] == '1';

  test(
    'live macOS FFI Central.nativeApple + bleng_central_retain/retire smoke',
    () async {
      _loadStandaloneImage();
      final bridge = _DirectMacosRetentionBridge();

      // 1. Construct Central.nativeApple() directly over dart:ffi and verify retention ABI
      //    against the exact same loaded image.
      final raw = ffi.Central.nativeApple();
      final ownerId = raw.ownerId();
      expect(ownerId, greaterThan(0));
      expect(raw.isActive(), isFalse);

      await bridge.hold(ownerId);
      final receipt = await raw.shutdownReceipt();
      expect(receipt.ownerClosed, isTrue);
      expect(receipt.failure, isNull);
      await bridge.retire(ownerId);
      raw.dispose();

      // 2. Verify createBlengCentral -> adapter -> close against real CoreBluetooth on macOS.
      final central = await createBlengCentral(lifecycle: bridge);
      expect(central.adapter.state, isNotNull);
      await central.close();
    },
    skip: !enabled
        ? 'Set BLENG_MACOS_SMOKE=1 and BLENG_MACOS_DYLIB on macOS (or run `just flutter::macos-smoke`).'
        : null,
  );
}
