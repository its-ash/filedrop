import 'dart:async';
import 'dart:io';

import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:permission_handler/permission_handler.dart';

import '../models/device.dart';
import '../models/events.dart';
import '../models/transfer.dart';
import '../services/filedrop_ffi_service.dart';
import '../services/wifi_direct_service.dart';

enum HomeFlowStage {
  idle,
  filePicker,
  deviceSelectSend,
  receiveMode,
  connected,
}

enum TransferTransport { wifi, direct }

enum SendLinkStage {
  checking,
  needWifi,
  ready,
  connecting,
  error,
}

enum ReceiveStage {
  checkingLan,
  needWifi,
  creatingGroup,
  wifiDirectError,
  waiting,
}

class ReceiveState {
  final ReceiveStage stage;
  final String? address;
  final String? networkName;
  final String? deviceName;
  final bool is5Ghz;
  final String? errorMessage;
  final TransferTransport? transport;

  const ReceiveState({
    this.stage = ReceiveStage.checkingLan,
    this.address,
    this.networkName,
    this.deviceName,
    this.is5Ghz = false,
    this.errorMessage,
    this.transport,
  });

  ReceiveState copyWith({
    ReceiveStage? stage,
    String? address,
    String? networkName,
    String? deviceName,
    bool? is5Ghz,
    String? errorMessage,
    TransferTransport? transport,
    bool clearError = false,
  }) =>
      ReceiveState(
        stage: stage ?? this.stage,
        address: address ?? this.address,
        networkName: networkName ?? this.networkName,
        deviceName: deviceName ?? this.deviceName,
        is5Ghz: is5Ghz ?? this.is5Ghz,
        errorMessage: clearError ? null : (errorMessage ?? this.errorMessage),
        transport: transport ?? this.transport,
      );
}

class SendLink {
  final SendLinkStage stage;
  final TransferTransport? transport;
  final bool directScanActive;
  final String? connectingName;
  final String? connectingDetail;
  final String? errorMessage;

  const SendLink({
    this.stage = SendLinkStage.checking,
    this.transport,
    this.directScanActive = false,
    this.connectingName,
    this.connectingDetail,
    this.errorMessage,
  });

  SendLink copyWith({
    SendLinkStage? stage,
    TransferTransport? transport,
    bool? directScanActive,
    String? connectingName,
    String? connectingDetail,
    String? errorMessage,
    bool clearError = false,
    bool clearConnecting = false,
  }) =>
      SendLink(
        stage: stage ?? this.stage,
        transport: transport ?? this.transport,
        directScanActive: directScanActive ?? this.directScanActive,
        connectingName:
            clearConnecting ? null : (connectingName ?? this.connectingName),
        connectingDetail:
            clearConnecting ? null : (connectingDetail ?? this.connectingDetail),
        errorMessage: clearError ? null : (errorMessage ?? this.errorMessage),
      );
}

class HomeFlowState {
  final HomeFlowStage stage;
  final List<String> filePaths;
  final Device? connectedPeer;
  final TransferTransport? activeTransport;
  final bool activeIs5Ghz;
  final ReceiveState receive;
  final SendLink send;

  const HomeFlowState({
    this.stage = HomeFlowStage.idle,
    this.filePaths = const [],
    this.connectedPeer,
    this.activeTransport,
    this.activeIs5Ghz = false,
    this.receive = const ReceiveState(),
    this.send = const SendLink(),
  });

  HomeFlowState copyWith({
    HomeFlowStage? stage,
    List<String>? filePaths,
    Device? connectedPeer,
    TransferTransport? activeTransport,
    bool? activeIs5Ghz,
    ReceiveState? receive,
    SendLink? send,
    bool clearPeer = false,
  }) =>
      HomeFlowState(
        stage: stage ?? this.stage,
        filePaths: filePaths ?? this.filePaths,
        connectedPeer: clearPeer ? null : (connectedPeer ?? this.connectedPeer),
        activeTransport: activeTransport ?? this.activeTransport,
        activeIs5Ghz: activeIs5Ghz ?? this.activeIs5Ghz,
        receive: receive ?? this.receive,
        send: send ?? this.send,
      );
}

class HomeFlowNotifier extends Notifier<HomeFlowState> {
  bool _directActive = false;
  bool _directScanning = false;
  int _generation = 0;
  Future<void>? _teardownFuture;

  @override
  HomeFlowState build() {
    ref.listen(fileDropEventsProvider, (previous, next) {
      next.whenData((event) {
        if (event is DeviceConnectedEvent) {
          final currentTransport = state.activeTransport ??
              state.receive.transport ??
              state.send.transport ??
              TransferTransport.wifi;
          final is5Ghz = state.activeIs5Ghz || state.receive.is5Ghz;
          if (state.stage == HomeFlowStage.receiveMode ||
              state.stage == HomeFlowStage.connected) {
            state = state.copyWith(
              stage: HomeFlowStage.connected,
              connectedPeer: event.device,
              activeTransport: currentTransport,
              activeIs5Ghz: is5Ghz,
            );
          }
        }
      });
    });
    return const HomeFlowState();
  }

  FileDropFfiService get _service => ref.read(fileDropServiceProvider);

  void startSend() {
    unawaited(_teardown());
    ref.read(activeTransfersProvider.notifier).clearAll();
    state = const HomeFlowState(stage: HomeFlowStage.filePicker);
  }

  Future<void> startReceive() async {
    final teardown = _teardown();
    final gen = _generation;
    ref.read(activeTransfersProvider.notifier).clearAll();
    state = const HomeFlowState(stage: HomeFlowStage.receiveMode);
    await teardown;
    if (!_receiving(gen)) return;
    await _prepareReceive(gen);
  }

  bool _receiving(int gen) =>
      gen == _generation && state.stage == HomeFlowStage.receiveMode;

  bool _sending(int gen) =>
      gen == _generation && state.stage == HomeFlowStage.deviceSelectSend;

  void _setReceive(ReceiveState Function(ReceiveState) f) =>
      state = state.copyWith(receive: f(state.receive));

  void _setSend(SendLink Function(SendLink) f) =>
      state = state.copyWith(send: f(state.send));

  Future<WifiStatus> _detectWifiStatus() async {
    final native = await WifiDirectService.instance.getWifiStatus();
    if (native != null) return native;
    String? ip;
    try {
      ip = await _service.checkUsableLan();
    } catch (_) {
      ip = null;
    }
    return WifiStatus(
      isWifiEnabled: ip != null,
      isWifiConnected: ip != null,
      wifiIp: ip,
    );
  }

  Future<void> _prepareReceive(int gen) async {
    _setReceive((_) => const ReceiveState());
    final wifi = await _detectWifiStatus();
    if (!_receiving(gen)) return;

    if (wifi.isWifiConnected && wifi.wifiIp != null) {
      await _startLanReceive(gen, wifi.wifiIp!);
      return;
    }

    if (!wifi.isWifiEnabled) {
      _setReceive((r) => r.copyWith(stage: ReceiveStage.needWifi));
      return;
    }

    await _startDirectReceive(gen);
  }

  Future<void> _startLanReceive(int gen, String wifiIp) async {
    try {
      await _service.ensureServerRunning();
      if (!_receiving(gen)) return;
      _service.updateSelfAddress(wifiIp);
      await _service.startDiscovery(_service.selfDevice);
    } catch (_) {
      // Surface address even if mDNS had a transient issue.
    }
    if (!_receiving(gen)) return;
    _setReceive(
      (r) => r.copyWith(
        stage: ReceiveStage.waiting,
        address: wifiIp,
        deviceName: _service.selfDevice.name,
        transport: TransferTransport.wifi,
      ),
    );
  }

  Future<void> _startDirectReceive(int gen) async {
    _setReceive(
      (r) => r.copyWith(stage: ReceiveStage.creatingGroup, clearError: true),
    );
    try {
      if (!await _requestWifiDirectPermission()) {
        if (!_receiving(gen)) return;
        _setReceive(
          (r) => r.copyWith(
            stage: ReceiveStage.wifiDirectError,
            errorMessage:
                'Permission was not granted, so Wi-Fi Direct cannot start.',
          ),
        );
        return;
      }

      final endpoint = await _service.ensureServerRunning();
      if (!_receiving(gen)) return;

      final group = await WifiDirectService.instance.createGroup(
        deviceName: _service.selfDevice.name,
        httpPort: endpoint.port,
        dataPort: endpoint.dataPort,
      );
      _directActive = true;
      if (!_receiving(gen)) {
        unawaited(_teardown());
        return;
      }

      _service.updateSelfAddress(group.address);
      try {
        await _service.startDiscovery(_service.selfDevice);
      } catch (_) {
        // P2P DNS-SD + direct probe still works even if LAN mDNS fails.
      }
      if (!_receiving(gen)) return;

      _setReceive(
        (r) => r.copyWith(
          stage: ReceiveStage.waiting,
          address: group.address,
          networkName: group.networkName,
          deviceName: _service.selfDevice.name,
          is5Ghz: group.is5Ghz,
          transport: TransferTransport.direct,
        ),
      );
    } on WifiDirectException catch (e) {
      if (!_receiving(gen)) return;
      _setReceive(
        (r) => r.copyWith(
          stage: ReceiveStage.wifiDirectError,
          errorMessage: e.message,
        ),
      );
    } catch (e) {
      if (!_receiving(gen)) return;
      _setReceive(
        (r) => r.copyWith(
          stage: ReceiveStage.wifiDirectError,
          errorMessage: 'Could not start Wi-Fi Direct: $e',
        ),
      );
    }
  }

  Future<void> filesPicked(List<String> filePaths) async {
    final teardown = _teardown();
    final gen = _generation;
    ref.read(nearbyDevicesProvider.notifier).clear();
    ref.read(wifiDirectPeersProvider.notifier).clear();
    state = HomeFlowState(
      stage: HomeFlowStage.deviceSelectSend,
      filePaths: filePaths,
    );
    await teardown;
    if (!_sending(gen)) return;
    await _prepareSendDiscovery(gen);
  }

  Future<void> _prepareSendDiscovery(int gen) async {
    _setSend((_) => const SendLink());
    final wifi = await _detectWifiStatus();
    if (!_sending(gen)) return;

    if (!wifi.isWifiEnabled && !wifi.isWifiConnected) {
      _setSend((s) => s.copyWith(stage: SendLinkStage.needWifi));
      return;
    }

    if (wifi.isWifiConnected && wifi.wifiIp != null) {
      _setSend((s) => s.copyWith(transport: TransferTransport.wifi));
      try {
        await _service.startDiscovery(_service.selfDevice);
      } catch (_) {
        // Still allow Wi-Fi Direct discovery below.
      }
      if (!_sending(gen)) return;

      var directOn = false;
      if (await _hasWifiDirectPermission()) {
        try {
          await WifiDirectService.instance.startPeerDiscovery();
          _directScanning = true;
          directOn = true;
        } catch (_) {
          directOn = false;
        }
      }
      if (!_sending(gen)) return;
      _setSend(
        (s) => s.copyWith(
          stage: SendLinkStage.ready,
          directScanActive: directOn,
          clearError: true,
        ),
      );
      return;
    }

    _setSend((s) => s.copyWith(transport: TransferTransport.direct));
    if (!await _requestWifiDirectPermission()) {
      if (!_sending(gen)) return;
      _setSend(
        (s) => s.copyWith(
          stage: SendLinkStage.error,
          errorMessage:
              'Permission was not granted, so nearby Wi-Fi Direct networks cannot be scanned.',
        ),
      );
      return;
    }

    try {
      await WifiDirectService.instance.startPeerDiscovery();
      _directScanning = true;
      if (!_sending(gen)) return;
      _setSend(
        (s) => s.copyWith(
          stage: SendLinkStage.ready,
          directScanActive: true,
          clearError: true,
        ),
      );
    } on WifiDirectException catch (e) {
      if (!_sending(gen)) return;
      _setSend(
        (s) => s.copyWith(stage: SendLinkStage.error, errorMessage: e.message),
      );
    } catch (e) {
      if (!_sending(gen)) return;
      _setSend(
        (s) => s.copyWith(
          stage: SendLinkStage.error,
          errorMessage: 'Could not scan nearby networks: $e',
        ),
      );
    }
  }

  Future<void> enableDirectScan() async {
    final gen = _generation;
    if (!_sending(gen)) return;
    if (!await _requestWifiDirectPermission()) return;
    if (!_sending(gen)) return;
    try {
      await WifiDirectService.instance.startPeerDiscovery();
      _directScanning = true;
      if (!_sending(gen)) return;
      _setSend((s) => s.copyWith(directScanActive: true));
    } catch (_) {
      // Ignore transient P2P scan failures while Wi-Fi LAN scan is active.
    }
  }

  Future<void> refreshNearby() async {
    if (state.stage != HomeFlowStage.deviceSelectSend) return;
    ref.read(nearbyDevicesProvider.notifier).clear();
    ref.read(wifiDirectPeersProvider.notifier).clear();
    await _prepareSendDiscovery(_generation);
  }

  Future<void> selectLanDevice(Device device) async {
    final gen = _generation;
    if (!_sending(gen)) return;
    _setSend(
      (s) => s.copyWith(
        stage: SendLinkStage.connecting,
        connectingName: device.name,
        connectingDetail: 'Waiting for ${device.name} to accept…',
        clearError: true,
      ),
    );

    try {
      await _service.ensureServerRunning();
      final totalBytes = await _totalSizeOf(state.filePaths);
      final connected = await _service.connectPeer(
        peerAddress: device.address,
        peerPort: device.port,
        fileCount: state.filePaths.length,
        totalBytes: totalBytes,
      );
      if (!_sending(gen)) return;

      await _stopDiscoveryOnly();
      final filesToSend = List<String>.from(state.filePaths);
      state = state.copyWith(
        stage: HomeFlowStage.connected,
        connectedPeer: connected,
        activeTransport: TransferTransport.wifi,
        activeIs5Ghz: false,
      );

      if (filesToSend.isNotEmpty) {
        await _service.sendFiles(
          peerAddress: connected.address,
          peerPort: connected.port,
          peerDeviceId: connected.deviceId,
          filePaths: filesToSend,
        );
      }
    } catch (e) {
      if (!_sending(gen)) return;
      _setSend(
        (s) => s.copyWith(
          stage: SendLinkStage.error,
          errorMessage: _cleanError(e),
          clearConnecting: true,
        ),
      );
    }
  }

  Future<void> selectDirectPeer(WifiDirectPeer peer) async {
    final gen = _generation;
    if (!_sending(gen)) return;
    _setSend(
      (s) => s.copyWith(
        stage: SendLinkStage.connecting,
        transport: TransferTransport.direct,
        connectingName: peer.deviceName,
        connectingDetail: 'Joining Wi-Fi Direct network…',
        clearError: true,
      ),
    );

    try {
      _directScanning = false;
      final connInfo = await WifiDirectService.instance.connectToPeer(peer);
      _directActive = true;
      if (!_sending(gen)) {
        unawaited(_teardown());
        return;
      }

      _setSend(
        (s) => s.copyWith(
          connectingDetail: 'Finding FileDrop on ${peer.deviceName}…',
        ),
      );

      final probed = await _probeWithRetry(
        address: connInfo.groupOwnerAddress,
        port: peer.httpPort,
        gen: gen,
      );
      if (!_sending(gen)) return;

      _setSend(
        (s) => s.copyWith(
          connectingDetail: 'Waiting for ${probed.name} to accept…',
        ),
      );

      await _service.ensureServerRunning();
      final totalBytes = await _totalSizeOf(state.filePaths);
      final connected = await _service.connectPeer(
        peerAddress: probed.address,
        peerPort: probed.port,
        fileCount: state.filePaths.length,
        totalBytes: totalBytes,
      );
      if (!_sending(gen)) return;

      await _stopDiscoveryOnly();
      final filesToSend = List<String>.from(state.filePaths);
      state = state.copyWith(
        stage: HomeFlowStage.connected,
        connectedPeer: connected,
        activeTransport: TransferTransport.direct,
        activeIs5Ghz: connInfo.is5Ghz,
      );

      if (filesToSend.isNotEmpty) {
        await _service.sendFiles(
          peerAddress: connected.address,
          peerPort: connected.port,
          peerDeviceId: connected.deviceId,
          filePaths: filesToSend,
        );
      }
    } on WifiDirectException catch (e) {
      if (!_sending(gen)) return;
      _setSend(
        (s) => s.copyWith(
          stage: SendLinkStage.error,
          errorMessage: e.message,
          clearConnecting: true,
        ),
      );
    } catch (e) {
      if (!_sending(gen)) return;
      _setSend(
        (s) => s.copyWith(
          stage: SendLinkStage.error,
          errorMessage: _cleanError(e),
          clearConnecting: true,
        ),
      );
    }
  }

  Future<Device> _probeWithRetry({
    required String address,
    required int port,
    required int gen,
  }) async {
    Object? lastError;
    for (var attempt = 0; attempt < 12; attempt++) {
      if (!_sending(gen)) {
        throw StateError('Cancelled');
      }
      try {
        return await _service.probePeer(address: address, port: port);
      } catch (e) {
        lastError = e;
        if (port != 0 && attempt == 3) {
          try {
            return await _service.probePeer(address: address, port: 0);
          } catch (_) {
            // Keep retrying.
          }
        }
        await Future<void>.delayed(const Duration(milliseconds: 500));
      }
    }
    throw Exception(
      'Connected to Wi-Fi Direct, but FileDrop receiver was not reachable ($lastError). '
      'Make sure the other device has Receive open.',
    );
  }

  Future<void> sendMoreFiles(List<String> filePaths) async {
    final peer = state.connectedPeer;
    if (peer == null || filePaths.isEmpty) return;
    await _service.sendFiles(
      peerAddress: peer.address,
      peerPort: peer.port,
      peerDeviceId: peer.deviceId,
      filePaths: filePaths,
    );
  }

  Future<void> openWifiPanel() => WifiDirectService.instance.openWifiPanel();

  Future<void> retry() async {
    if (state.stage == HomeFlowStage.receiveMode) {
      final teardown = _teardown();
      final gen = _generation;
      await teardown;
      if (!_receiving(gen)) return;
      await _prepareReceive(gen);
    } else if (state.stage == HomeFlowStage.deviceSelectSend) {
      final teardown = _teardown();
      final gen = _generation;
      await teardown;
      if (!_sending(gen)) return;
      await _prepareSendDiscovery(gen);
    }
  }

  Future<bool> _hasWifiDirectPermission() async {
    if (await Permission.nearbyWifiDevices.isGranted) return true;
    return await Permission.locationWhenInUse.isGranted;
  }

  Future<bool> _requestWifiDirectPermission() async {
    final nearby = await Permission.nearbyWifiDevices.request();
    if (nearby.isGranted) return true;
    final loc = await Permission.locationWhenInUse.request();
    return loc.isGranted;
  }

  Future<int> _totalSizeOf(List<String> paths) async {
    var total = 0;
    for (final p in paths) {
      try {
        total += await File(p).length();
      } catch (_) {
        // Ignore unreadable file sizes during handshake summary.
      }
    }
    return total;
  }

  String _cleanError(Object error) {
    final raw = error.toString();
    if (raw.contains('receiver declined')) {
      return 'The other device declined the connection.';
    }
    return raw.replaceFirst('Exception: ', '');
  }

  void disconnect() {
    ref.read(activeTransfersProvider.notifier).clearAll();
    unawaited(_teardown());
    state = const HomeFlowState();
  }

  void reset({bool keepLink = false}) {
    if (keepLink) {
      unawaited(_stopDiscoveryOnly());
    } else {
      unawaited(_teardown());
    }
    state = const HomeFlowState();
  }

  void back() {
    switch (state.stage) {
      case HomeFlowStage.idle:
      case HomeFlowStage.filePicker:
      case HomeFlowStage.receiveMode:
        reset();
      case HomeFlowStage.deviceSelectSend:
        unawaited(_teardown());
        state = HomeFlowState(
          stage: HomeFlowStage.filePicker,
          filePaths: state.filePaths,
        );
      case HomeFlowStage.connected:
        disconnect();
    }
  }

  Future<void> _stopDiscoveryOnly() async {
    final wasScanning = _directScanning;
    _directScanning = false;
    await Future.wait([
      _service.stopDiscovery().catchError((_) {}),
      if (wasScanning) WifiDirectService.instance.stopPeerDiscovery().catchError((_) {}),
    ]);
  }

  Future<void> _teardown() {
    _generation++;
    final prev = _teardownFuture;
    final wasDirect = _directActive;
    final wasScanning = _directScanning;
    _directActive = false;
    _directScanning = false;
    late final Future<void> fut;
    fut = () async {
      if (prev != null) await prev;
      await Future.wait([
        _service.stopDiscovery().catchError((_) {}),
        if (wasScanning) WifiDirectService.instance.stopPeerDiscovery().catchError((_) {}),
        if (_service.isServerRunning) _service.stopServer().catchError((_) {}),
        if (wasDirect) WifiDirectService.instance.removeGroup().catchError((_) {}),
      ]);
      if (identical(_teardownFuture, fut)) _teardownFuture = null;
    }();
    _teardownFuture = fut;
    return fut;
  }
}

final homeFlowProvider = NotifierProvider<HomeFlowNotifier, HomeFlowState>(
  HomeFlowNotifier.new,
);

final fileDropServiceProvider = Provider<FileDropFfiService>((ref) {
  final service = FileDropFfiService.instance;
  ref.onDispose(service.dispose);
  return service;
});

final fileDropEventsProvider = StreamProvider<FileDropEvent>((ref) {
  return ref.watch(fileDropServiceProvider).events;
});

class NearbyDevicesNotifier extends Notifier<Map<String, Device>> {
  @override
  Map<String, Device> build() {
    ref.listen(fileDropEventsProvider, (previous, next) {
      next.whenData((event) {
        if (event is DeviceDiscoveredEvent) {
          state = {...state, event.device.deviceId: event.device};
        } else if (event is DeviceDisconnectedEvent) {
          final updated = Map<String, Device>.from(state)..remove(event.deviceId);
          state = updated;
        }
      });
    });
    return const {};
  }

  void clear() => state = const {};
}

final nearbyDevicesProvider =
    NotifierProvider<NearbyDevicesNotifier, Map<String, Device>>(
  NearbyDevicesNotifier.new,
);

class WifiDirectPeersNotifier extends Notifier<List<WifiDirectPeer>> {
  StreamSubscription<List<WifiDirectPeer>>? _sub;

  @override
  List<WifiDirectPeer> build() {
    _sub?.cancel();
    _sub = WifiDirectService.instance.peersStream.listen(
      (peers) => state = peers,
      onError: (_) {},
    );
    ref.onDispose(() => _sub?.cancel());
    return const [];
  }

  void clear() => state = const [];
}

final wifiDirectPeersProvider =
    NotifierProvider<WifiDirectPeersNotifier, List<WifiDirectPeer>>(
  WifiDirectPeersNotifier.new,
);

class ActiveTransfersNotifier extends Notifier<Map<String, TransferProgress>> {
  @override
  Map<String, TransferProgress> build() {
    ref.listen(fileDropEventsProvider, (previous, next) {
      next.whenData(_handle);
    });
    return const {};
  }

  void clearFinished() {
    state = {
      for (final e in state.entries)
        if (e.value.status == TransferStatus.inProgress ||
            e.value.status == TransferStatus.paused ||
            e.value.status == TransferStatus.queued ||
            e.value.status == TransferStatus.connecting)
          e.key: e.value,
    };
  }

  void clearAll() => state = const {};

  void setExportedPath(String transferId, String exportedPath) {
    final existing = state[transferId];
    if (existing == null) return;
    state = {
      ...state,
      transferId: existing.copyWith(exportedPath: exportedPath),
    };
  }

  void _handle(FileDropEvent event) {
    switch (event) {
      case TransferStartedEvent e:
        state = {
          ...state,
          e.transferId: TransferProgress(
            transferId: e.transferId,
            fileName: e.fileName,
            bytesTransferred: 0,
            totalBytes: e.totalBytes,
            status: TransferStatus.inProgress,
            bytesPerSec: 0,
            outgoing: e.outgoing,
          ),
        };
      case TransferProgressEvent e:
        final existing = state[e.progress.transferId];
        state = {
          ...state,
          e.progress.transferId: e.progress.copyWith(
            exportedPath: existing?.exportedPath,
          ),
        };
      case TransferPausedEvent e:
        final existing = state[e.transferId];
        if (existing != null) {
          state = {
            ...state,
            e.transferId: existing.copyWith(status: TransferStatus.paused),
          };
        }
      case TransferCompletedEvent e:
        final existing = state[e.transferId];
        if (existing != null) {
          state = {
            ...state,
            e.transferId: existing.copyWith(
              bytesTransferred: existing.totalBytes,
              status: TransferStatus.completed,
            ),
          };
          if (!e.outgoing && e.savedPath != null && e.savedPath!.isNotEmpty) {
            unawaited(
              WifiDirectService.instance
                  .exportToDownloads(
                    sourcePath: e.savedPath!,
                    fileName: existing.fileName,
                  )
                  .then((exported) {
                    if (exported != null) {
                      setExportedPath(e.transferId, exported);
                    }
                  }),
            );
          }
        }
        ref.invalidate(transferHistoryProvider);
      case TransferFailedEvent e:
        final existing = state[e.transferId];
        if (existing != null) {
          state = {
            ...state,
            e.transferId: existing.copyWith(
              status: TransferStatus.failed,
              error: e.error,
            ),
          };
        }
        ref.invalidate(transferHistoryProvider);
      default:
        break;
    }
  }
}

final activeTransfersProvider =
    NotifierProvider<ActiveTransfersNotifier, Map<String, TransferProgress>>(
  ActiveTransfersNotifier.new,
);

class PairingRequestsNotifier extends Notifier<List<PairingRequestedEvent>> {
  @override
  List<PairingRequestedEvent> build() {
    ref.listen(fileDropEventsProvider, (previous, next) {
      next.whenData((event) {
        if (event is PairingRequestedEvent) {
          state = [...state, event];
        }
      });
    });
    return const [];
  }

  void dismiss(String deviceId) {
    state = state.where((r) => r.deviceId != deviceId).toList();
  }
}

final pairingRequestsProvider =
    NotifierProvider<PairingRequestsNotifier, List<PairingRequestedEvent>>(
  PairingRequestsNotifier.new,
);

final transferHistoryProvider = FutureProvider<List<TransferRecord>>((ref) {
  return ref.watch(fileDropServiceProvider).getTransferHistory();
});
