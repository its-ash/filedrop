import 'dart:async';

import 'package:flutter/services.dart';

class WifiStatus {
  final bool isWifiEnabled;
  final bool isWifiConnected;
  final String? wifiIp;
  final bool is5GhzSupported;

  const WifiStatus({
    required this.isWifiEnabled,
    required this.isWifiConnected,
    this.wifiIp,
    this.is5GhzSupported = false,
  });
}

class WifiDirectPeer {
  final String deviceAddress;
  final String deviceName;
  final bool isGroupOwner;
  final bool isFileDrop;
  final String? networkName;
  final String? passphrase;
  final int httpPort;
  final int dataPort;
  final int frequency;
  final String status;

  const WifiDirectPeer({
    required this.deviceAddress,
    required this.deviceName,
    required this.isGroupOwner,
    required this.isFileDrop,
    this.networkName,
    this.passphrase,
    this.httpPort = 0,
    this.dataPort = 0,
    this.frequency = 0,
    this.status = 'available',
  });

  bool get is5Ghz => frequency >= 5000;

  factory WifiDirectPeer.fromMap(Map<Object?, Object?> map) => WifiDirectPeer(
        deviceAddress: (map['deviceAddress'] as String?) ?? '',
        deviceName: (map['deviceName'] as String?) ?? 'Nearby Device',
        isGroupOwner: (map['isGroupOwner'] as bool?) ?? false,
        isFileDrop: (map['isFileDrop'] as bool?) ?? false,
        networkName: map['networkName'] as String?,
        passphrase: map['passphrase'] as String?,
        httpPort: (map['httpPort'] as num?)?.toInt() ?? 0,
        dataPort: (map['dataPort'] as num?)?.toInt() ?? 0,
        frequency: (map['frequency'] as num?)?.toInt() ?? 0,
        status: (map['status'] as String?) ?? 'available',
      );
}

class WifiDirectGroupInfo {
  final String address;
  final String networkName;
  final String? passphrase;
  final int frequency;
  final bool is5Ghz;

  const WifiDirectGroupInfo({
    required this.address,
    required this.networkName,
    this.passphrase,
    this.frequency = 0,
    this.is5Ghz = false,
  });
}

class WifiDirectConnectionInfo {
  final String groupOwnerAddress;
  final bool isGroupOwner;
  final int frequency;
  final bool is5Ghz;

  const WifiDirectConnectionInfo({
    required this.groupOwnerAddress,
    required this.isGroupOwner,
    this.frequency = 0,
    this.is5Ghz = false,
  });
}

class WifiDirectService {
  WifiDirectService._();
  static final WifiDirectService instance = WifiDirectService._();

  static const MethodChannel _channel =
      MethodChannel('com.itsash.filedrop/wifi_direct');
  static const EventChannel _eventsChannel =
      EventChannel('com.itsash.filedrop/wifi_direct_events');

  Stream<List<WifiDirectPeer>>? _peersStream;

  Stream<List<WifiDirectPeer>> get peersStream {
    return _peersStream ??= _eventsChannel.receiveBroadcastStream().map((raw) {
      if (raw is! List) return const <WifiDirectPeer>[];
      return raw
          .whereType<Map<Object?, Object?>>()
          .map(WifiDirectPeer.fromMap)
          .toList(growable: false);
    });
  }

  Future<String> getDeviceName() async {
    try {
      final name = await _channel.invokeMethod<String>('getDeviceName');
      if (name != null && name.trim().isNotEmpty) return name.trim();
    } on PlatformException {
      // Fallback on unsupported platforms / tests.
    } on MissingPluginException {
      // Fallback in unit tests.
    }
    return 'Android Device';
  }

  Future<WifiStatus?> getWifiStatus() async {
    try {
      final map = await _channel.invokeMapMethod<String, dynamic>('getWifiStatus');
      if (map == null) return null;
      return WifiStatus(
        isWifiEnabled: map['isWifiEnabled'] as bool? ?? false,
        isWifiConnected: map['isWifiConnected'] as bool? ?? false,
        wifiIp: map['wifiIp'] as String?,
        is5GhzSupported: map['is5GhzSupported'] as bool? ?? false,
      );
    } on PlatformException {
      return null;
    } on MissingPluginException {
      return null;
    }
  }

  Future<bool> isWifiEnabled() async {
    try {
      return await _channel.invokeMethod<bool>('isWifiEnabled') ?? false;
    } on PlatformException {
      return false;
    } on MissingPluginException {
      return false;
    }
  }

  Future<void> openWifiPanel() async {
    try {
      await _channel.invokeMethod<void>('openWifiPanel');
    } on PlatformException {
      // Ignored.
    } on MissingPluginException {
      // Ignored.
    }
  }

  Future<WifiDirectGroupInfo> createGroup({
    required String deviceName,
    required int httpPort,
    required int dataPort,
  }) async {
    try {
      final map = await _channel.invokeMapMethod<String, dynamic>('createGroup', {
        'deviceName': deviceName,
        'httpPort': httpPort,
        'dataPort': dataPort,
      });
      final address = map?['address'] as String?;
      if (address == null || address.isEmpty) {
        throw const WifiDirectException(
          'Wi-Fi Direct group was created but no group owner address was returned.',
        );
      }
      return WifiDirectGroupInfo(
        address: address,
        networkName: (map?['networkName'] as String?) ?? 'Wi-Fi Direct',
        passphrase: map?['passphrase'] as String?,
        frequency: (map?['frequency'] as num?)?.toInt() ?? 0,
        is5Ghz: (map?['is5Ghz'] as bool?) ?? false,
      );
    } on PlatformException catch (e) {
      throw WifiDirectException(_messageFor(e), code: e.code);
    }
  }

  Future<void> startPeerDiscovery() async {
    try {
      await _channel.invokeMethod<void>('startPeerDiscovery');
    } on PlatformException catch (e) {
      throw WifiDirectException(_messageFor(e), code: e.code);
    } on MissingPluginException {
      // Ignored in tests.
    }
  }

  Future<void> stopPeerDiscovery() async {
    try {
      await _channel.invokeMethod<void>('stopPeerDiscovery');
    } on PlatformException {
      // Ignored.
    } on MissingPluginException {
      // Ignored.
    }
  }

  Future<WifiDirectConnectionInfo> connectToPeer(WifiDirectPeer peer) async {
    try {
      final map = await _channel.invokeMapMethod<String, dynamic>('connectToPeer', {
        'deviceAddress': peer.deviceAddress,
        'networkName': peer.networkName,
        'passphrase': peer.passphrase,
      });
      final address = map?['groupOwnerAddress'] as String?;
      if (address == null || address.isEmpty) {
        throw const WifiDirectException('No Wi-Fi Direct address was returned.');
      }
      return WifiDirectConnectionInfo(
        groupOwnerAddress: address,
        isGroupOwner: (map?['isGroupOwner'] as bool?) ?? false,
        frequency: (map?['frequency'] as num?)?.toInt() ?? 0,
        is5Ghz: (map?['is5Ghz'] as bool?) ?? false,
      );
    } on PlatformException catch (e) {
      throw WifiDirectException(_messageFor(e), code: e.code);
    }
  }

  Future<void> removeGroup() async {
    try {
      await _channel.invokeMethod<void>('removeGroup');
    } on PlatformException catch (e) {
      throw WifiDirectException(_messageFor(e), code: e.code);
    } on MissingPluginException {
      // Ignored.
    }
  }

  Future<void> acquireTransferLock() async {
    try {
      await _channel.invokeMethod<void>('acquireTransferLock');
    } on PlatformException {
      // Non-fatal.
    } on MissingPluginException {
      // Non-fatal.
    }
  }

  Future<void> releaseTransferLock() async {
    try {
      await _channel.invokeMethod<void>('releaseTransferLock');
    } on PlatformException {
      // Non-fatal.
    } on MissingPluginException {
      // Non-fatal.
    }
  }

  Future<String?> exportToDownloads({
    required String sourcePath,
    required String fileName,
  }) async {
    try {
      return await _channel.invokeMethod<String>('exportToDownloads', {
        'sourcePath': sourcePath,
        'fileName': fileName,
      });
    } on PlatformException {
      return null;
    } on MissingPluginException {
      return null;
    }
  }

  String _messageFor(PlatformException e) {
    return switch (e.code) {
      'WIFI_DISABLED' => 'Wi-Fi is turned off. Turn on Wi-Fi and try again.',
      'PERMISSION_DENIED' =>
        'FileDrop needs nearby-devices/location permission to use Wi-Fi Direct.',
      'P2P_UNSUPPORTED' => 'This device does not support Wi-Fi Direct.',
      'BUSY' => 'Wi-Fi Direct is busy. Try again in a moment.',
      'NO_GROUP_INFO' =>
        e.message ?? 'Could not determine the Wi-Fi Direct group address.',
      'NO_PEERS' =>
        'No nearby device in receive mode was found. Ask the other person to open Receive.',
      _ => e.message ?? 'Wi-Fi Direct request failed (${e.code}).',
    };
  }
}

class WifiDirectException implements Exception {
  const WifiDirectException(this.message, {this.code});

  final String message;
  final String? code;

  @override
  String toString() => 'WifiDirectException: $message';
}
