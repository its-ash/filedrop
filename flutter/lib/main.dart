import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:path_provider/path_provider.dart';
import 'package:theme/theme.dart';

import 'models/transfer.dart';
import 'providers/filedrop_providers.dart';
import 'screens/home_screen.dart';
import 'services/wifi_direct_service.dart';
import 'widgets/incoming_transfer_sheet.dart';

void main() {
  runApp(const ProviderScope(child: FileDropApp()));
}

class FileDropApp extends StatelessWidget {
  const FileDropApp({super.key});

  @override
  Widget build(BuildContext context) {
    return UiApp(
      title: 'FileDrop',
      navigatorKey: _rootNavigatorKey,
      home: const _FileDropStartup(),
    );
  }
}

final _rootNavigatorKey = GlobalKey<NavigatorState>();

class _FileDropStartup extends ConsumerStatefulWidget {
  const _FileDropStartup();

  @override
  ConsumerState<_FileDropStartup> createState() => _FileDropStartupState();
}

class _FileDropStartupState extends ConsumerState<_FileDropStartup> {
  late final Future<void> _initFuture = _init();

  Future<void> _init() async {
    final service = ref.read(fileDropServiceProvider);
    final results = await Future.wait([
      getApplicationSupportDirectory(),
      WifiDirectService.instance.getDeviceName(),
    ]);
    final appDataDir = results[0] as dynamic;
    final deviceName = results[1] as String;
    await service.init(
      deviceName: deviceName,
      appDataDir: appDataDir.path as String,
    );
  }

  @override
  Widget build(BuildContext context) {
    return FutureBuilder<void>(
      future: _initFuture,
      builder: (context, snapshot) {
        if (snapshot.connectionState != ConnectionState.done) {
          return const Scaffold(
            body: Center(child: CircularProgressIndicator()),
          );
        }
        if (snapshot.hasError) {
          return Scaffold(
            body: Center(
              child: Padding(
                padding: const EdgeInsets.all(24),
                child: Text(
                  'Failed to start FileDrop engine:\n${snapshot.error}',
                  textAlign: TextAlign.center,
                ),
              ),
            ),
          );
        }
        return const _AppShell();
      },
    );
  }
}

class _AppShell extends ConsumerStatefulWidget {
  const _AppShell();

  @override
  ConsumerState<_AppShell> createState() => _AppShellState();
}

class _AppShellState extends ConsumerState<_AppShell> {
  bool _sheetOpen = false;
  bool _lockHeld = false;

  @override
  void dispose() {
    if (_lockHeld) {
      unawaited(WifiDirectService.instance.releaseTransferLock());
    }
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    ref.listen(pairingRequestsProvider, (previous, next) {
      if (next.isNotEmpty && !_sheetOpen) {
        final request = next.first;
        _sheetOpen = true;
        UiSheet.show<bool>(
          context,
          padding: EdgeInsets.zero,
          child: IncomingTransferSheet(request: request),
        ).then((decided) {
          _sheetOpen = false;
          ref.read(pairingRequestsProvider.notifier).dismiss(request.deviceId);
          if (decided == null) {
            unawaited(
              ref
                  .read(fileDropServiceProvider)
                  .rejectTransfer(request.deviceId)
                  .catchError((_) {}),
            );
          }
        });
      }
    });

    ref.listen(activeTransfersProvider, (previous, next) {
      final hasInFlight = next.values.any(
        (t) =>
            t.status == TransferStatus.inProgress ||
            t.status == TransferStatus.connecting ||
            t.status == TransferStatus.queued,
      );
      if (hasInFlight && !_lockHeld) {
        _lockHeld = true;
        unawaited(WifiDirectService.instance.acquireTransferLock());
      } else if (!hasInFlight && _lockHeld) {
        _lockHeld = false;
        unawaited(WifiDirectService.instance.releaseTransferLock());
      }
    });

    return const HomeScreen();
  }
}
