import 'dart:async';

import 'package:uuid/uuid.dart';

import '../models/device.dart';
import '../models/events.dart';
import '../models/transfer.dart';
import '../src/rust/api.dart' as frb;
import '../src/rust/frb_generated.dart';

class FileDropFfiService {
  FileDropFfiService._();
  static final FileDropFfiService instance = FileDropFfiService._();

  final _bindings = _RustBindings();
  final StreamController<FileDropEvent> _eventsController =
      StreamController<FileDropEvent>.broadcast();
  StreamSubscription<frb.FileDropEventDto>? _eventsSubscription;

  Stream<FileDropEvent> get events => _eventsController.stream;

  bool _initialized = false;
  Device? _selfDevice;
  int _serverPort = 0;
  int _dataPort = 0;
  bool _serverRunning = false;

  Device get selfDevice {
    final device = _selfDevice;
    if (device == null) {
      throw StateError('FileDropFfiService.selfDevice read before init()');
    }
    return device;
  }

  bool get isServerRunning => _serverRunning;
  int get serverPort => _serverPort;
  int get dataPort => _dataPort;

  Future<String> init({
    required String deviceName,
    required String appDataDir,
  }) async {
    if (_initialized) {
      return selfDevice.deviceId;
    }
    if (!RustLib.instance.initialized) {
      await RustLib.init();
    }
    final deviceId =
        await _bindings.initEngine(deviceName: deviceName, appDataDir: appDataDir);
    _initialized = true;
    _selfDevice = Device(
      deviceId: deviceId,
      name: deviceName,
      address: '',
      port: 0,
      platform: 'android',
      paired: false,
    );
    _startEventForwarding();
    return deviceId;
  }

  void updateSelfAddress(String address) {
    final self = _selfDevice;
    if (self == null) return;
    _selfDevice = Device(
      deviceId: self.deviceId,
      name: self.name,
      address: address,
      port: _serverPort,
      platform: self.platform,
      paired: self.paired,
    );
  }

  Future<({String address, int port, int dataPort})> startServer() async {
    final result = await _bindings.startServer();
    _serverRunning = true;
    _serverPort = result.port;
    _dataPort = result.dataPort;
    final self = _selfDevice;
    if (self != null) {
      _selfDevice = Device(
        deviceId: self.deviceId,
        name: self.name,
        address: result.address,
        port: result.port,
        platform: self.platform,
        paired: self.paired,
      );
    }
    return result;
  }

  Future<void> stopServer() async {
    _serverRunning = false;
    _serverPort = 0;
    _dataPort = 0;
    final self = _selfDevice;
    if (self != null) {
      _selfDevice = Device(
        deviceId: self.deviceId,
        name: self.name,
        address: '',
        port: 0,
        platform: self.platform,
        paired: self.paired,
      );
    }
    await _bindings.stopServer();
  }

  Future<({String address, int port, int dataPort})> ensureServerRunning() async {
    if (_serverRunning && _serverPort != 0) {
      return (
        address: _selfDevice?.address ?? '',
        port: _serverPort,
        dataPort: _dataPort,
      );
    }
    return startServer();
  }

  Future<String?> checkUsableLan() => frb.checkUsableLan();

  Future<void> startDiscovery(Device selfDevice) =>
      _bindings.startDiscovery(selfDevice);

  Future<void> stopDiscovery() => _bindings.stopDiscovery();

  Future<List<Device>> getNearbyDevices() => _bindings.getNearbyDevices();

  Future<Device> probePeer({required String address, int port = 0}) =>
      _bindings.probePeer(address: address, port: port);

  Future<Device> connectPeer({
    required String peerAddress,
    required int peerPort,
    required int fileCount,
    required int totalBytes,
  }) =>
      _bindings.connectPeer(
        peerAddress: peerAddress,
        peerPort: peerPort,
        fileCount: fileCount,
        totalBytes: totalBytes,
      );

  Future<Map<String, dynamic>> pairDevice({
    required String peerDeviceId,
    required String peerName,
  }) =>
      _bindings.pairDevice(peerDeviceId: peerDeviceId, peerName: peerName);

  Future<List<String>> sendFiles({
    required String peerAddress,
    required int peerPort,
    required String peerDeviceId,
    required List<String> filePaths,
  }) =>
      _bindings.sendFiles(
        peerAddress: peerAddress,
        peerPort: peerPort,
        peerDeviceId: peerDeviceId,
        filePaths: filePaths,
      );

  Future<void> acceptTransfer(String transferId) =>
      _bindings.acceptTransfer(transferId);
  Future<void> rejectTransfer(String transferId) =>
      _bindings.rejectTransfer(transferId);
  Future<void> pauseTransfer(String transferId) =>
      _bindings.pauseTransfer(transferId);
  Future<void> resumeTransfer(String transferId) =>
      _bindings.resumeTransfer(transferId);
  Future<void> cancelTransfer(String transferId) =>
      _bindings.cancelTransfer(transferId);

  Future<TransferProgress> getTransferStatus(String transferId) =>
      _bindings.getTransferStatus(transferId);

  Future<List<TransferRecord>> getTransferHistory() =>
      _bindings.getTransferHistory();

  void _startEventForwarding() {
    _eventsSubscription = _bindings.subscribeEvents().listen(
      (dto) {
        final event = _bindings.toFileDropEvent(dto);
        if (event != null) {
          _eventsController.add(event);
        }
      },
      onError: (Object error, StackTrace stackTrace) {
        _eventsController.addError(error, stackTrace);
      },
    );
  }

  void dispose() {
    _eventsSubscription?.cancel();
    _eventsController.close();
  }
}

class _RustBindings {
  Future<String> initEngine({
    required String deviceName,
    required String appDataDir,
  }) async {
    final id = await frb.initEngine(
      deviceName: deviceName,
      appDataDir: appDataDir,
    );
    return id.toString();
  }

  Future<({String address, int port, int dataPort})> startServer() async {
    final endpoint = await frb.startServer();
    return (
      address: endpoint.address,
      port: endpoint.port,
      dataPort: endpoint.dataPort,
    );
  }

  Future<void> stopServer() => frb.stopServer();

  Future<void> startDiscovery(Device selfDevice) => frb.startDiscovery(
        selfDevice: frb.DiscoveredDeviceDto(
          deviceId: UuidValue.fromString(selfDevice.deviceId),
          name: selfDevice.name,
          address: selfDevice.address,
          port: selfDevice.port,
          platform: selfDevice.platform,
          paired: selfDevice.paired,
        ),
      );

  Future<void> stopDiscovery() => frb.stopDiscovery();

  Future<List<Device>> getNearbyDevices() async {
    final devices = await frb.getNearbyDevices();
    return devices.map(_deviceFromDto).toList();
  }

  Future<Device> probePeer({required String address, required int port}) async {
    final dto = await frb.probePeer(address: address, port: port);
    return _deviceFromDto(dto);
  }

  Future<Device> connectPeer({
    required String peerAddress,
    required int peerPort,
    required int fileCount,
    required int totalBytes,
  }) async {
    final dto = await frb.connectPeer(
      peerAddress: peerAddress,
      peerPort: peerPort,
      fileCount: fileCount,
      totalBytes: BigInt.from(totalBytes),
    );
    return _deviceFromDto(dto);
  }

  Future<Map<String, dynamic>> pairDevice({
    required String peerDeviceId,
    required String peerName,
  }) async {
    final payload = await frb.pairDevice(
      peerDeviceId: UuidValue.fromString(peerDeviceId),
      peerName: peerName,
    );
    return {
      'version': payload.version,
      'device_id': payload.deviceId.toString(),
      'device_name': payload.deviceName,
      'address': payload.address,
      'port': payload.port,
      'token': payload.token,
      'expires_at': payload.expiresAt.toInt(),
    };
  }

  Future<List<String>> sendFiles({
    required String peerAddress,
    required int peerPort,
    required String peerDeviceId,
    required List<String> filePaths,
  }) async {
    final ids = await frb.sendFiles(
      peerAddress: peerAddress,
      peerPort: peerPort,
      peerDeviceId: UuidValue.fromString(peerDeviceId),
      filePaths: filePaths,
    );
    return ids.map((id) => id.toString()).toList();
  }

  Future<void> acceptTransfer(String transferId) =>
      frb.acceptTransfer(transferId: UuidValue.fromString(transferId));

  Future<void> rejectTransfer(String transferId) =>
      frb.rejectTransfer(transferId: UuidValue.fromString(transferId));

  Future<void> pauseTransfer(String transferId) =>
      frb.pauseTransfer(transferId: UuidValue.fromString(transferId));

  Future<void> resumeTransfer(String transferId) =>
      frb.resumeTransfer(transferId: UuidValue.fromString(transferId));

  Future<void> cancelTransfer(String transferId) =>
      frb.cancelTransfer(transferId: UuidValue.fromString(transferId));

  Future<TransferProgress> getTransferStatus(String transferId) async {
    final dto =
        await frb.getTransferStatus(transferId: UuidValue.fromString(transferId));
    return _progressFromDto(dto);
  }

  Future<List<TransferRecord>> getTransferHistory() async {
    final records = await frb.getTransferHistory();
    return records.map(_recordFromDto).toList();
  }

  Stream<frb.FileDropEventDto> subscribeEvents() => frb.subscribeEvents();

  FileDropEvent? toFileDropEvent(frb.FileDropEventDto dto) {
    return switch (dto) {
      frb.FileDropEventDto_DeviceDiscovered(:final device) =>
        DeviceDiscoveredEvent(_deviceFromDto(device)),
      frb.FileDropEventDto_DeviceConnected(:final device, :final dataPort) =>
        DeviceConnectedEvent(device: _deviceFromDto(device), dataPort: dataPort),
      frb.FileDropEventDto_PairingRequested(
        :final deviceId,
        :final deviceName,
        :final token,
      ) =>
        PairingRequestedEvent(
          deviceId: deviceId.toString(),
          deviceName: deviceName,
          token: token,
        ),
      frb.FileDropEventDto_TransferStarted(
        :final transferId,
        :final fileName,
        :final totalBytes,
        :final outgoing,
      ) =>
        TransferStartedEvent(
          transferId: transferId.toString(),
          fileName: fileName,
          totalBytes: totalBytes.toInt(),
          outgoing: outgoing,
        ),
      frb.FileDropEventDto_TransferProgress(:final progress) =>
        TransferProgressEvent(_progressFromDto(progress)),
      frb.FileDropEventDto_TransferPaused(:final transferId) =>
        TransferPausedEvent(transferId.toString()),
      frb.FileDropEventDto_TransferCompleted(
        :final transferId,
        :final sha256,
        :final savedPath,
        :final outgoing,
      ) =>
        TransferCompletedEvent(
          transferId: transferId.toString(),
          sha256: sha256,
          savedPath: savedPath,
          outgoing: outgoing,
        ),
      frb.FileDropEventDto_TransferFailed(
        :final transferId,
        :final error,
        :final outgoing,
      ) =>
        TransferFailedEvent(
          transferId: transferId.toString(),
          error: error,
          outgoing: outgoing,
        ),
      frb.FileDropEventDto_DeviceDisconnected(:final deviceId) =>
        DeviceDisconnectedEvent(deviceId.toString()),
    };
  }

  Device _deviceFromDto(frb.DiscoveredDeviceDto dto) => Device(
        deviceId: dto.deviceId.toString(),
        name: dto.name,
        address: dto.address,
        port: dto.port,
        platform: dto.platform,
        paired: dto.paired,
      );

  TransferProgress _progressFromDto(frb.TransferProgressDto dto) =>
      TransferProgress(
        transferId: dto.transferId.toString(),
        fileName: dto.fileName,
        bytesTransferred: dto.bytesTransferred.toInt(),
        totalBytes: dto.totalBytes.toInt(),
        status: _statusFromDto(dto.status),
        bytesPerSec: dto.bytesPerSec,
        error: dto.error,
        outgoing: dto.outgoing,
      );

  TransferStatus _statusFromDto(frb.TransferStatusDto status) =>
      switch (status) {
        frb.TransferStatusDto.queued => TransferStatus.queued,
        frb.TransferStatusDto.connecting => TransferStatus.connecting,
        frb.TransferStatusDto.inProgress => TransferStatus.inProgress,
        frb.TransferStatusDto.paused => TransferStatus.paused,
        frb.TransferStatusDto.completed => TransferStatus.completed,
        frb.TransferStatusDto.failed => TransferStatus.failed,
        frb.TransferStatusDto.cancelled => TransferStatus.cancelled,
      };

  TransferRecord _recordFromDto(frb.TransferRecordDto dto) => TransferRecord(
        id: dto.id.toString(),
        fileName: dto.fileName,
        fileSizeBytes: dto.fileSizeBytes.toInt(),
        peerDeviceId: dto.peerDeviceId.toString(),
        peerName: dto.peerName,
        outgoing: dto.outgoing,
        status: switch (dto.status) {
          frb.TransferRecordStatusDto.completed => 'Completed',
          frb.TransferRecordStatusDto.failed => 'Failed',
          frb.TransferRecordStatusDto.cancelled => 'Cancelled',
        },
        sha256: dto.sha256,
        startedAt: dto.startedAt.toInt(),
        completedAt: dto.completedAt.toInt(),
        savedPath: dto.savedPath,
      );
}

class FileDropFfiException implements Exception {
  final String message;
  const FileDropFfiException(this.message);
  @override
  String toString() => 'FileDropFfiException: $message';
}
