import 'dart:async';

import 'package:flutter_bleng/flutter_bleng.dart';
import 'package:material_ui/material_ui.dart';

import 'scene/ids.dart';
import 'scene/scene_bridge.dart';
import 'scene/scene_harness_registry.dart';
import 'scene/scene_runner.dart';
import 'workbench/workbench_controller.dart';

void main() {
  WidgetsFlutterBinding.ensureInitialized();
  runApp(const BlengWorkbenchApp());
}

/// Formal Flutter RF consumer workbench exposing the pinned machine surface
/// (`run-status`, `action-ledger`, canonical control IDs) and in-process file-IPC
/// scene watcher.
class BlengWorkbenchApp extends StatefulWidget {
  const BlengWorkbenchApp({
    super.key,
    this.createCentral,
    this.sceneBridge,
    this.registry,
    this.startWatcher = true,
  });

  final Future<BlengCentral> Function()? createCentral;
  final SceneBridge? sceneBridge;
  final SceneHarnessRegistry? registry;
  final bool startWatcher;

  @override
  State<BlengWorkbenchApp> createState() => _BlengWorkbenchAppState();
}

class _BlengWorkbenchAppState extends State<BlengWorkbenchApp> {
  late final SceneHarnessRegistry _registry;
  late final WorkbenchController _controller;
  void Function()? _stopWatcher;

  @override
  void initState() {
    super.initState();
    _registry = widget.registry ?? SceneHarnessRegistry();
    _controller = WorkbenchController(
      registry: _registry,
      createCentral: widget.createCentral,
    );
    if (widget.startWatcher) {
      unawaited(_bootWatcher());
    }
  }

  Future<void> _bootWatcher() async {
    final bridge = widget.sceneBridge ?? await resolveDefaultSceneBridge();
    if (!mounted || bridge == null) return;
    _stopWatcher = startSceneWatcher(bridge, _registry);
  }

  @override
  void dispose() {
    _stopWatcher?.call();
    _controller.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    return MaterialApp(
      title: 'BLEngine Flutter Workbench',
      theme: ThemeData(
        colorScheme: ColorScheme.fromSeed(seedColor: Colors.indigo),
        useMaterial3: true,
      ),
      home: AnimatedBuilder(
        animation: _controller,
        builder: (BuildContext context, Widget? _) =>
            _WorkbenchShell(controller: _controller),
      ),
    );
  }
}

class _WorkbenchShell extends StatelessWidget {
  const _WorkbenchShell({required this.controller});

  final WorkbenchController controller;

  @override
  Widget build(BuildContext context) {
    final runStatus = controller.buildRunStatus();
    final ledger = controller.buildActionLedger();
    return Scaffold(
      appBar: AppBar(
        title: const Text(
          'BLEngine Flutter Host',
          key: Key(WorkbenchIds.title),
        ),
      ),
      body: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: <Widget>[
          // Pinned machine surface (always mounted, never scrolls out of viewport).
          Container(
            padding: const EdgeInsets.all(12),
            color: const Color(0xFFF3F4F6),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: <Widget>[
                Text(
                  'page=${controller.page} state=${controller.sessionState}',
                  key: const Key(WorkbenchIds.state),
                ),
                const SizedBox(height: 4),
                Text(
                  runStatus,
                  key: const Key(WorkbenchIds.runStatus),
                  maxLines: 3,
                  overflow: TextOverflow.ellipsis,
                  style: const TextStyle(fontSize: 11, fontFamily: 'monospace'),
                ),
                const SizedBox(height: 4),
                Text(
                  ledger,
                  key: const Key(WorkbenchIds.actionLedger),
                  maxLines: 4,
                  overflow: TextOverflow.ellipsis,
                  style: const TextStyle(fontSize: 10, fontFamily: 'monospace'),
                ),
                const SizedBox(height: 8),
                Wrap(
                  key: const Key(WorkbenchIds.sessionControls),
                  spacing: 8,
                  runSpacing: 6,
                  children: <Widget>[
                    ElevatedButton(
                      key: const Key(WorkbenchIds.startSession),
                      onPressed: controller.sessionState == 'started' ||
                              controller.sessionState == 'starting'
                          ? null
                          : () => unawaited(controller.startSession()),
                      child: const Text('Start Session'),
                    ),
                    OutlinedButton(
                      key: const Key(WorkbenchIds.closeSession),
                      onPressed: controller.sessionState == 'started'
                          ? () => unawaited(controller.closeSession())
                          : null,
                      child: const Text('Close Session'),
                    ),
                    ElevatedButton(
                      key: const Key(WorkbenchIds.startScan),
                      onPressed: controller.sessionState == 'started'
                          ? () => unawaited(controller.startScan())
                          : null,
                      child: const Text('Start Scan'),
                    ),
                    OutlinedButton(
                      key: const Key(WorkbenchIds.nextScanEvent),
                      onPressed: controller.scanPhase == 'running'
                          ? () => unawaited(controller.pullNextScanEvent())
                          : null,
                      child: const Text('Next Scan Event'),
                    ),
                    OutlinedButton(
                      key: const Key(WorkbenchIds.stopScan),
                      onPressed: controller.scanPhase == 'running' ||
                              controller.scanPhase == 'starting'
                          ? () => unawaited(controller.stopScan())
                          : null,
                      child: const Text('Stop Scan'),
                    ),
                  ],
                ),
              ],
            ),
          ),
          // Scrollable human inspection area below the pinned machine surface.
          Expanded(
            key: const Key(WorkbenchIds.content),
            child: ListView(
              padding: const EdgeInsets.all(12),
              children: <Widget>[
                Text('Scan latest: ${controller.latestAd?.localName ?? "none"}'),
                Text('Link: ${controller.linkState} (${controller.linkEnd})'),
                Text('GATT: ${controller.gattPhase} read=${controller.gattReadPhase}'),
                Text(
                  'Notify: ${controller.notifyPhase} total=${controller.notifyTotal} latest=${controller.notifyLatestText ?? "none"}',
                ),
                if (controller.sessionError != null)
                  Text(
                    'Error: ${controller.sessionError}',
                    style: const TextStyle(color: Colors.red),
                  ),
              ],
            ),
          ),
        ],
      ),
    );
  }
}
