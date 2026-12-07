import 'dart:async';

import 'package:flutter_bleng/flutter_bleng.dart';
import 'package:material_ui/material_ui.dart';

void main() {
  runApp(const BlengQuickstartApp());
}

/// Minimal runnable sample demonstrating `flutter_bleng` on Android, iOS, and macOS.
class BlengQuickstartApp extends StatelessWidget {
  const BlengQuickstartApp({super.key, this.createCentral});

  final Future<BlengCentral> Function()? createCentral;

  @override
  Widget build(BuildContext context) {
    return MaterialApp(
      title: 'BLEngine Flutter Quickstart',
      theme: ThemeData(
        colorScheme: ColorScheme.fromSeed(seedColor: Colors.teal),
        useMaterial3: true,
      ),
      home: QuickstartHomePage(
        createCentral: createCentral ?? () => createBlengCentral(),
      ),
    );
  }
}

class QuickstartHomePage extends StatefulWidget {
  const QuickstartHomePage({super.key, required this.createCentral});

  final Future<BlengCentral> Function() createCentral;

  @override
  State<QuickstartHomePage> createState() => _QuickstartHomePageState();
}

class _QuickstartHomePageState extends State<QuickstartHomePage> {
  BlengCentral? _central;
  BlengScan? _scan;
  StreamSubscription<BlengScanEvent>? _scanSub;
  bool _busy = false;
  bool _scanning = false;
  String _status = 'idle';
  String? _error;
  final Map<String, BlengScanAdvertisement> _seen =
      <String, BlengScanAdvertisement>{};

  Future<void> _startSession() async {
    if (_busy || _central != null) return;
    setState(() {
      _busy = true;
      _status = 'starting';
      _error = null;
    });
    try {
      final central = await widget.createCentral();
      if (!mounted) {
        await central.close();
        return;
      }
      setState(() {
        _central = central;
        _status = 'started (${central.adapter.state.name})';
      });
    } on BlengOperationException catch (error) {
      if (!mounted) return;
      setState(() {
        _status = 'failed';
        _error = error.failure.toString();
      });
    } catch (error) {
      if (!mounted) return;
      setState(() {
        _status = 'failed';
        _error = error.toString();
      });
    } finally {
      if (mounted) {
        setState(() {
          _busy = false;
        });
      }
    }
  }

  Future<void> _toggleScan() async {
    final central = _central;
    if (central == null) return;
    if (_scanning) {
      await _stopScan();
      return;
    }
    setState(() {
      _seen.clear();
      _error = null;
      _scanning = true;
      _status = 'scanning';
    });
    try {
      final scan = central.beginScan();
      _scan = scan;
      await scan.waitUntilStarted(const Duration(seconds: 5));
      _scanSub = scan
          .events(pollTimeout: const Duration(seconds: 2))
          .listen(
            (event) {
              if (!mounted || !identical(_scan, scan)) return;
              switch (event) {
                case BlengScanAdvertisement():
                  setState(() {
                    _seen[event.peripheral.key] = event;
                  });
                case BlengScanEnded(:final end):
                  setState(() {
                    _scanning = false;
                    _status = 'scan ended (${end.reason.name})';
                  });
              }
            },
            onError: (Object error) {
              if (!mounted || !identical(_scan, scan)) return;
              setState(() {
                _scanning = false;
                _error = error is BlengOperationException
                    ? error.failure.toString()
                    : error.toString();
                _status = 'scan error';
              });
            },
          );
    } on BlengOperationException catch (error) {
      if (!mounted) return;
      setState(() {
        _scanning = false;
        _error = error.failure.toString();
        _status = 'scan failed';
      });
    }
  }

  Future<void> _stopScan() async {
    final scan = _scan;
    final sub = _scanSub;
    _scan = null;
    _scanSub = null;
    await sub?.cancel();
    if (scan == null) return;
    try {
      await scan.beginStop().wait(const Duration(seconds: 5));
    } on BlengOperationException {
      // Best-effort stop during UI toggle/close.
    }
    scan.detach();
    if (!mounted) return;
    setState(() {
      _scanning = false;
      _status = 'started (${_central?.adapter.state.name ?? "unknown"})';
    });
  }

  Future<void> _closeSession() async {
    if (_busy || _central == null) return;
    setState(() {
      _busy = true;
      _status = 'closing';
    });
    try {
      await _stopScan();
      final central = _central;
      if (central == null) return;
      await central.close();
      if (!mounted) return;
      setState(() {
        _central = null;
        _status = 'closed';
        _error = null;
      });
    } on BlengOperationException catch (error) {
      if (!mounted) return;
      setState(() {
        _status = 'close failed';
        _error = error.failure.toString();
      });
    } finally {
      if (mounted) {
        setState(() {
          _busy = false;
        });
      }
    }
  }

  @override
  void dispose() {
    unawaited(_scanSub?.cancel());
    _scan?.detach();
    final central = _central;
    if (central != null) {
      unawaited(central.close());
    }
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final items = _seen.values.toList();
    return Scaffold(
      appBar: AppBar(title: const Text('BLEngine Flutter Quickstart')),
      body: Padding(
        padding: const EdgeInsets.all(16),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: <Widget>[
            Text('Status: $_status', key: const Key('quickstart-status')),
            if (_error != null)
              Padding(
                padding: const EdgeInsets.only(top: 8),
                child: Text(
                  _error!,
                  style: const TextStyle(color: Colors.red),
                ),
              ),
            const SizedBox(height: 12),
            Wrap(
              spacing: 8,
              runSpacing: 8,
              children: <Widget>[
                ElevatedButton(
                  key: const Key('quickstart-start'),
                  onPressed: !_busy && _central == null ? _startSession : null,
                  child: const Text('Start Session'),
                ),
                ElevatedButton(
                  key: const Key('quickstart-scan'),
                  onPressed: !_busy && _central != null ? _toggleScan : null,
                  child: Text(_scanning ? 'Stop Scan' : 'Start Scan'),
                ),
                OutlinedButton(
                  key: const Key('quickstart-close'),
                  onPressed: !_busy && _central != null ? _closeSession : null,
                  child: const Text('Close Session'),
                ),
              ],
            ),
            const SizedBox(height: 16),
            Expanded(
              child: ListView.builder(
                itemCount: items.length,
                itemBuilder: (BuildContext context, int index) {
                  final ad = items[index];
                  return ListTile(
                    title: Text(ad.localName ?? '(unnamed)'),
                    subtitle: Text(ad.peripheral.key),
                    trailing: Text(ad.rssi != null ? '${ad.rssi} dBm' : ''),
                  );
                },
              ),
            ),
          ],
        ),
      ),
    );
  }
}
