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

  File _resolveFile(String relativePath) =>
      File('${rootDir.path}${Platform.pathSeparator}$relativePath');

  Directory _resolveDir(String relativePath) =>
      Directory('${rootDir.path}${Platform.pathSeparator}$relativePath');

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
