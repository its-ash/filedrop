import 'device.dart';
import 'transfer.dart';

sealed class FileDropEvent {
  const FileDropEvent();

  static FileDropEvent? fromJson(Map<String, dynamic> json) {
    final type = json['type'] as String?;
    final data = json['data'] as Map<String, dynamic>? ?? const {};
    switch (type) {
      case 'DeviceDiscovered':
        return DeviceDiscoveredEvent(
          Device.fromJson(data['device'] as Map<String, dynamic>),
        );
      case 'DeviceConnected':
        return DeviceConnectedEvent(
          device: Device.fromJson(data['device'] as Map<String, dynamic>),
          dataPort: (data['data_port'] as num?)?.toInt() ?? 0,
        );
      case 'PairingRequested':
        return PairingRequestedEvent(
          deviceId: data['device_id'] as String,
          deviceName: data['device_name'] as String,
          token: data['token'] as String,
        );
      case 'TransferStarted':
        return TransferStartedEvent(
          transferId: data['transfer_id'] as String,
          fileName: data['file_name'] as String,
          totalBytes: (data['total_bytes'] as num).toInt(),
          outgoing: data['outgoing'] as bool? ?? true,
        );
      case 'TransferProgress':
        return TransferProgressEvent(
          TransferProgress.fromJson(data['progress'] as Map<String, dynamic>),
        );
      case 'TransferPaused':
        return TransferPausedEvent(data['transfer_id'] as String);
      case 'TransferCompleted':
        return TransferCompletedEvent(
          transferId: data['transfer_id'] as String,
          sha256: data['sha256'] as String,
          savedPath: data['saved_path'] as String?,
          outgoing: data['outgoing'] as bool? ?? true,
        );
      case 'TransferFailed':
        return TransferFailedEvent(
          transferId: data['transfer_id'] as String,
          error: data['error'] as String,
          outgoing: data['outgoing'] as bool? ?? true,
        );
      case 'DeviceDisconnected':
        return DeviceDisconnectedEvent(data['device_id'] as String);
      default:
        return null;
    }
  }
}

class DeviceDiscoveredEvent extends FileDropEvent {
  final Device device;
  const DeviceDiscoveredEvent(this.device);
}

class DeviceConnectedEvent extends FileDropEvent {
  final Device device;
  final int dataPort;
  const DeviceConnectedEvent({required this.device, required this.dataPort});
}

class PairingRequestedEvent extends FileDropEvent {
  final String deviceId;
  final String deviceName;
  final String token;
  const PairingRequestedEvent({
    required this.deviceId,
    required this.deviceName,
    required this.token,
  });
}

class TransferStartedEvent extends FileDropEvent {
  final String transferId;
  final String fileName;
  final int totalBytes;
  final bool outgoing;
  const TransferStartedEvent({
    required this.transferId,
    required this.fileName,
    required this.totalBytes,
    required this.outgoing,
  });
}

class TransferProgressEvent extends FileDropEvent {
  final TransferProgress progress;
  const TransferProgressEvent(this.progress);
}

class TransferPausedEvent extends FileDropEvent {
  final String transferId;
  const TransferPausedEvent(this.transferId);
}

class TransferCompletedEvent extends FileDropEvent {
  final String transferId;
  final String sha256;
  final String? savedPath;
  final bool outgoing;
  const TransferCompletedEvent({
    required this.transferId,
    required this.sha256,
    this.savedPath,
    required this.outgoing,
  });
}

class TransferFailedEvent extends FileDropEvent {
  final String transferId;
  final String error;
  final bool outgoing;
  const TransferFailedEvent({
    required this.transferId,
    required this.error,
    required this.outgoing,
  });
}

class DeviceDisconnectedEvent extends FileDropEvent {
  final String deviceId;
  const DeviceDisconnectedEvent(this.deviceId);
}
