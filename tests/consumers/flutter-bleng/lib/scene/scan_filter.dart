import 'dart:typed_data';

import 'package:flutter_bleng/flutter_bleng.dart';

/// Pure Dart constants and formatting helpers matching `frontends/scene-contract/scanFilter.ts`.
final RegExp canonicalUuidPattern = RegExp(
  r'^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$',
);

const String cccdUuid = '00002902-0000-1000-8000-00805f9b34fb';
const String cudUuid = '00002901-0000-1000-8000-00805f9b34fb';
const String defaultObservationTimeoutText = '5000';
const String defaultWriteText = '01';
const int expectedMtu = 247;
const int evidenceLimit = 48;

const String cancelledCode = 'bleng.cancelled';
const String observationTimeoutCode = 'bleng.timeout';
const String notSupportedSuffix = '.not_supported';

bool isNotSupportedCode(String? code) =>
    code != null &&
    (code == 'not_supported' || code.endsWith(notSupportedSuffix));

String formatFailureText(BlengFailureInfo failure) {
  final platform = failure.platform;
  if (platform == null) {
    return '${failure.domain.name}/${failure.code}: ${failure.message}';
  }
  final code = platform.code == null ? '' : '/${platform.code}';
  final name = platform.name == null ? '' : ' ${platform.name}';
  final message = platform.message == null ? '' : ': ${platform.message}';
  return '${failure.domain.name}/${failure.code}: ${failure.message} [${platform.platform.name}$code$name$message]';
}

class ParsedScanFilter {
  const ParsedScanFilter({required this.uuids, this.error});

  final List<String> uuids;
  final String? error;
}

ParsedScanFilter parseScanFilter(String text) {
  final items = text
      .split(',')
      .map((item) => item.trim().toLowerCase())
      .where((item) => item.isNotEmpty)
      .toList();
  for (final item in items) {
    if (!canonicalUuidPattern.hasMatch(item)) {
      final truncated = item.length > 40 ? item.substring(0, 40) : item;
      return ParsedScanFilter(
        uuids: const <String>[],
        error: 'Not a full 128-bit UUID: $truncated',
      );
    }
  }
  return ParsedScanFilter(uuids: items.toSet().toList());
}

String formatBinaryBytes(Uint8List bytes) {
  final limit = bytes.length < 16 ? bytes.length : 16;
  final prefix = <String>[
    for (var i = 0; i < limit; i++) bytes[i].toRadixString(16).padLeft(2, '0'),
  ].join(' ');
  final suffix = bytes.length > 16 ? ' …' : '';
  return '${bytes.length} bytes [$prefix$suffix]';
}

String formatPlainHex(Uint8List bytes) => bytes
    .map((byte) => byte.toRadixString(16).padLeft(2, '0'))
    .join();

Uint8List? parseHexPayload(String text) {
  final cleaned = text.replaceAll(RegExp(r'[\s:-]+'), '').trim();
  if (cleaned.isEmpty) {
    return Uint8List(0);
  }
  if (cleaned.length.isOdd || !RegExp(r'^[0-9a-fA-F]+$').hasMatch(cleaned)) {
    return null;
  }
  final out = Uint8List(cleaned.length ~/ 2);
  for (var i = 0; i < out.length; i++) {
    out[i] = int.parse(cleaned.substring(i * 2, i * 2 + 2), radix: 16);
  }
  return out;
}
