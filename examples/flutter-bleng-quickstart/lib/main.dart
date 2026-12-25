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
  BlengScan? _pendingScan;
  Future<bool>? _pendingScanStart;
  Future<void>? _scanTeardown;
  StreamSubscription<BlengScanEvent>? _scanSub;
  int _scanGeneration = 0;
  bool _busy = false;
  bool _scanning = false;
  String _status = 'idle';
  String? _error;
  final Map<String, BlengScanAdvertisement> _seen =
      <String, BlengScanAdvertisement>{};

  Future<void> _runScanTeardown(Future<void> Function() task) {
    final previous = _scanTeardown;
    final Future<void> next = previous == null
        ? task()
        : previous.catchError((_) {}).then((_) => task());
    _scanTeardown = next;
    unawaited(
      next.whenComplete(() {
        if (identical(_scanTeardown, next)) {
          _scanTeardown = null;
          if (mounted) setState(() {});
        }
      }),
    );
    return next;
  }

  Future<void> _stopStartedScan(BlengScan scan) async {
    try {
      await scan.beginStop().wait(const Duration(seconds: 5));
    } catch (_) {
      // Best-effort stop during UI toggle/close/recovery.
    }
    scan.detach();
  }

  Future<void> _retireFailedScanStart(BlengScan scan) async {
    try {
      await scan.cancelStart();
    } catch (_) {}
    var started = scan.isScanning;
    if (!started) {
      try {
        await scan.waitUntilStarted(const Duration(seconds: 1));
        started = true;
      } catch (_) {}
    }
    if (started) {
      await _stopStartedScan(scan);
    } else {
      scan.detach();
    }
  }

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
        await central.close().catchError((_) {});
        return;
      }
      setState(() {
        _central = central;
        _status = 'started (${central.adapter.state.name})';
      });
    } on BlengStartupCleanupException catch (error) {
      await error.close().catchError((_) {});
      if (!mounted) return;
      setState(() {
        _status = 'failed';
        _error = error.failure.toString();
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
    if (_busy || _scanTeardown != null || central == null) return;
    if (_scanning) {
      await _stopScan();
      return;
    }
    final generation = ++_scanGeneration;
    setState(() {
      _seen.clear();
      _error = null;
      _scanning = true;
      _status = 'scanning';
    });
    final BlengScan scan;
    try {
      scan = central.beginScan();
    } on BlengOperationException catch (error) {
      if (!mounted || _scanGeneration != generation) return;
      setState(() {
        _scanning = false;
        _error = error.failure.toString();
        _status = 'scan failed';
      });
      return;
    } catch (error) {
      if (!mounted || _scanGeneration != generation) return;
      setState(() {
        _scanning = false;
        _error = error.toString();
        _status = 'scan failed';
      });
      return;
    }

    Object? startError;
    // Share one `waitUntilStarted` Future so `_stopScan()` never collides on Rust's
    // single-consumer `ResultSlot`.
    final startFuture = scan
        .waitUntilStarted(const Duration(seconds: 5))
        .then(
          (_) => true,
          onError: (Object error) {
            startError = error;
            return false;
          },
        );
    _pendingScan = scan;
    _pendingScanStart = startFuture;

    final started = await startFuture;
    final stillOwned = identical(_pendingScan, scan);
    if (stillOwned) {
      _pendingScan = null;
      _pendingScanStart = null;
    }
    if (!stillOwned) {
      // `_stopScan()` or `dispose()` already took ownership of retiring `scan`.
      return;
    }
    if (!started) {
      await _runScanTeardown(() => _retireFailedScanStart(scan));
      if (!mounted || _scanGeneration != generation) return;
      setState(() {
        _scanning = false;
        _error = startError is BlengOperationException
            ? (startError as BlengOperationException).failure.toString()
            : startError.toString();
        _status = 'scan failed';
      });
      return;
    }
    if (!mounted ||
        _scanGeneration != generation ||
        !identical(_central, central)) {
      await _runScanTeardown(() => _stopStartedScan(scan));
      return;
    }

    _scan = scan;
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
                _scan = null;
                _scanSub = null;
                if (end.reason == BlengEndReason.overflowed) {
                  unawaited(_runScanTeardown(() => _stopStartedScan(scan)));
                } else {
                  scan.detach();
                }
                setState(() {
                  _scanning = false;
                  _status = 'scan ended (${end.reason.name})';
                });
            }
          },
          onError: (Object error) {
            if (!mounted || !identical(_scan, scan)) return;
            _scan = null;
            _scanSub = null;
            unawaited(_runScanTeardown(() => _stopStartedScan(scan)));
            setState(() {
              _scanning = false;
              _error = error is BlengOperationException
                  ? error.failure.toString()
                  : error.toString();
              _status = 'scan error';
            });
          },
        );
  }

  Future<void> _stopScan({bool updateStatus = true}) async {
    final stopGeneration = ++_scanGeneration;
    final pending = _pendingScan;
    final pendingStart = _pendingScanStart;
    final scan = _scan;
    final sub = _scanSub;
    _pendingScan = null;
    _pendingScanStart = null;
    _scan = null;
    _scanSub = null;
    if (pending == null && scan == null && sub == null) {
      if (_scanTeardown != null) {
        await _scanTeardown;
      }
      if (mounted &&
          updateStatus &&
          !_busy &&
          _central != null &&
          _scanGeneration == stopGeneration) {
        setState(() {
          _scanning = false;
          _status = 'started (${_central!.adapter.state.name})';
        });
      } else if (mounted && _scanGeneration == stopGeneration) {
        setState(() {
          _scanning = false;
        });
      }
      return;
    }
    await _runScanTeardown(() async {
      await sub?.cancel();
      if (pending != null) {
        try {
          await pending.cancelStart();
        } catch (_) {}
        final started = pendingStart != null
            ? await pendingStart
            : pending.isScanning;
        if (started) {
          await _stopStartedScan(pending);
        } else {
          await _retireFailedScanStart(pending);
        }
      }
      if (scan != null) {
        await _stopStartedScan(scan);
      }
    });
    if (mounted &&
        updateStatus &&
        !_busy &&
        _central != null &&
        _scanGeneration == stopGeneration) {
      setState(() {
        _scanning = false;
        _status = 'started (${_central!.adapter.state.name})';
      });
    } else if (mounted && _scanGeneration == stopGeneration) {
      setState(() {
        _scanning = false;
      });
    }
  }

  Future<void> _closeSession() async {
    if (_busy || _central == null) return;
    setState(() {
      _busy = true;
      _status = 'closing';
    });
    final central = _central;
    try {
      await _stopScan(updateStatus: false);
      if (central == null) return;
      await central.close();
      if (!mounted) return;
      setState(() {
        _central = null;
        _seen.clear();
        _status = 'closed';
        _error = null;
      });
    } on BlengOperationException catch (error) {
      if (!mounted) return;
      setState(() {
        if (central != null && central.isClosed) {
          _central = null;
          _seen.clear();
        }
        _status = 'close failed';
        _error = error.failure.toString();
      });
    } catch (error) {
      if (!mounted) return;
      setState(() {
        if (central != null && central.isClosed) {
          _central = null;
          _seen.clear();
        }
        _status = 'close failed';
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

  @override
  void dispose() {
    _scanGeneration++;
    final pending = _pendingScan;
    final pendingStart = _pendingScanStart;
    final scan = _scan;
    final sub = _scanSub;
    final teardown = _scanTeardown;
    _pendingScan = null;
    _pendingScanStart = null;
    _scan = null;
    _scanSub = null;
    _scanTeardown = null;
    final central = _central;
    _central = null;
    unawaited(() async {
      await sub?.cancel().catchError((_) {});
      if (teardown != null) {
        await teardown.catchError((_) {});
      }
      if (pending != null) {
        try {
          await pending.cancelStart();
        } catch (_) {}
        final started = pendingStart != null
            ? await pendingStart.catchError((_) => pending.isScanning)
            : pending.isScanning;
        if (started) {
          await _stopStartedScan(pending).catchError((_) {});
        } else {
          await _retireFailedScanStart(pending).catchError((_) {});
        }
      }
      if (scan != null) {
        await _stopStartedScan(scan).catchError((_) {});
      }
      if (central != null) {
        await central.close().catchError((_) {});
      }
    }());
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
                  onPressed: !_busy && _scanTeardown == null && _central != null
                      ? _toggleScan
                      : null,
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
