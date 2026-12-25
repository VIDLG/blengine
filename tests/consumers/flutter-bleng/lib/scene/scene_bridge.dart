import 'dart:io';

import 'package:flutter/services.dart';

/// File-mailbox transport matching `tools/platform/{android,ios}/app_ipc.py`.
abstract class SceneBridge {
  Future<String?> readText(String relativePath);
  Future<void> writeText(String relativePath, String content);
  Future<void> deletePath(String relativePath);
  Future<bool> exists(String relativePath);
}

/// Directory-backed `dart:io` implementation with atomic `.tmp -> rename` writes.
class DirectorySceneBridge implements SceneBridge {
  DirectorySceneBridge(this.rootDir);

  final Directory rootDir;
  int _tmpSeq = 0;

  String _confinedPath(String relativePath) {
    if (relativePath.contains('\u0000')) {
      throw ArgumentError.value(
        relativePath,
        'relativePath',
        'must not contain NUL bytes',
      );
    }
    final trimmed = relativePath.trim();
    if (trimmed.isEmpty ||
        trimmed.startsWith('/') ||
        trimmed.startsWith('\\') ||
        RegExp(r'^[A-Za-z]:').hasMatch(trimmed)) {
      throw ArgumentError.value(relativePath, 'relativePath', 'must be relative');
    }
    final segments = trimmed
        .split(RegExp(r'[/\\]'))
        .where((s) => s.isNotEmpty)
        .toList();
    if (segments.isEmpty || segments.any((s) => s == '.' || s == '..')) {
      throw ArgumentError.value(
        relativePath,
        'relativePath',
        'path escapes scene root',
      );
    }
    final sep = Platform.pathSeparator;
    final canonicalRoot = rootDir.existsSync()
        ? rootDir.resolveSymbolicLinksSync()
        : rootDir.absolute.path;
    final rootPrefix = canonicalRoot.endsWith(sep)
        ? canonicalRoot
        : '$canonicalRoot$sep';
    var current = canonicalRoot;
    for (final segment in segments) {
      current = '$current$sep$segment';
      final type = FileSystemEntity.typeSync(current, followLinks: false);
      if (type == FileSystemEntityType.link) {
        throw ArgumentError.value(
          relativePath,
          'relativePath',
          'symlink escapes or is disallowed inside scene root',
        );
      }
      if (type != FileSystemEntityType.notFound) {
        final resolved = Directory(current).resolveSymbolicLinksSync();
        if (resolved == canonicalRoot || !resolved.startsWith(rootPrefix)) {
          throw ArgumentError.value(
            relativePath,
            'relativePath',
            'path escapes scene root',
          );
        }
      }
    }
    return current;
  }

  File _resolveFile(String relativePath) => File(_confinedPath(relativePath));

  Directory _resolveDir(String relativePath) => Directory(_confinedPath(relativePath));

  @override
  Future<String?> readText(String relativePath) async {
    final file = _resolveFile(relativePath);
    if (!await file.exists()) {
      return null;
    }
    return file.readAsString();
  }

  @override
  Future<void> writeText(String relativePath, String content) async {
    final file = _resolveFile(relativePath);
    await file.parent.create(recursive: true);
    _tmpSeq += 1;
    final tmp = File(
      '${file.path}.tmp.${DateTime.now().microsecondsSinceEpoch}.$_tmpSeq',
    );
    await tmp.writeAsString(content, flush: true);
    await tmp.rename(file.path);
  }

  @override
  Future<void> deletePath(String relativePath) async {
    final file = _resolveFile(relativePath);
    if (await file.exists()) {
      await file.delete();
      return;
    }
    final dir = _resolveDir(relativePath);
    if (await dir.exists()) {
      await dir.delete(recursive: true);
    }
  }

  @override
  Future<bool> exists(String relativePath) async {
    final file = _resolveFile(relativePath);
    if (await file.exists()) {
      return true;
    }
    return _resolveDir(relativePath).exists();
  }
}

/// Resolves the exact host-accessible container directory:
/// - `BLENG_SCENE_IPC_DIR` env var when set (macOS / desktop harness)
/// - `dev.blengine.flutter_host/scene_dir` MethodChannel (`applicationInfo.dataDir` on Android, `Documents` on iOS/macOS)
Future<SceneBridge?> resolveDefaultSceneBridge() async {
  final envDir = Platform.environment['BLENG_SCENE_IPC_DIR'];
  if (envDir != null && envDir.trim().isNotEmpty) {
    final dir = Directory(envDir.trim());
    await dir.create(recursive: true);
    return DirectorySceneBridge(dir);
  }
  const channel = MethodChannel('dev.blengine.flutter_host/scene_dir');
  try {
    final path = await channel.invokeMethod<String>('getSceneDir');
    if (path != null && path.isNotEmpty) {
      return DirectorySceneBridge(Directory(path));
    }
  } catch (_) {
    return null;
  }
  return null;
}
