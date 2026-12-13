import 'package:flutter/material.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:theme/theme.dart';

import '../models/device.dart';
import '../providers/filedrop_providers.dart';
import '../services/wifi_direct_service.dart';

class NearbyDevicesBody extends ConsumerWidget {
  const NearbyDevicesBody({
    super.key,
    this.onDeviceSelected,
    this.onDirectPeerSelected,
    this.showEnableDirectScan = false,
    this.onEnableDirectScan,
    this.emptyTitle,
    this.emptySubtitle,
  });

  final ValueChanged<Device>? onDeviceSelected;
  final ValueChanged<WifiDirectPeer>? onDirectPeerSelected;
  final bool showEnableDirectScan;
  final VoidCallback? onEnableDirectScan;
  final String? emptyTitle;
  final String? emptySubtitle;

  @override
  Widget build(BuildContext context, WidgetRef ref) {
    final lanDevices = ref.watch(nearbyDevicesProvider).values.toList();
    final directPeers = ref.watch(wifiDirectPeersProvider);

    if (lanDevices.isEmpty && directPeers.isEmpty) {
      return Center(
        child: Padding(
          padding: const EdgeInsets.all(24),
          child: Column(
            mainAxisSize: MainAxisSize.min,
            children: [
              const UiSpinner(size: 40),
              const SizedBox(height: 20),
              Text(
                emptyTitle ?? 'Searching nearby devices & networks…',
                textAlign: TextAlign.center,
                style: context.text.titleMedium,
              ),
              const SizedBox(height: 8),
              Text(
                emptySubtitle ??
                    'Ask the other person to tap Receive in FileDrop.',
                textAlign: TextAlign.center,
                style: context.text.bodyMedium?.copyWith(
                  color: context.colors.textMuted,
                ),
              ),
              if (showEnableDirectScan && onEnableDirectScan != null) ...[
                const SizedBox(height: 20),
                UiButton(
                  'Scan Wi-Fi Direct networks',
                  variant: UiButtonVariant.soft,
                  icon: Icons.wifi_tethering_rounded,
                  onPressed: onEnableDirectScan,
                ),
              ],
            ],
          ),
        ),
      );
    }

    return ListView(
      padding: const EdgeInsets.fromLTRB(16, 4, 16, 20),
      children: [
        if (lanDevices.isNotEmpty) ...[
          const UiSectionHeader('On Wi-Fi'),
          const SizedBox(height: 8),
          for (final device in lanDevices) ...[
            _LanDeviceTile(device: device, onTap: onDeviceSelected),
            const SizedBox(height: 8),
          ],
          const SizedBox(height: 8),
        ],
        if (directPeers.isNotEmpty) ...[
          const UiSectionHeader('Nearby Wi-Fi Direct networks'),
          const SizedBox(height: 8),
          for (final peer in directPeers) ...[
            _DirectPeerTile(peer: peer, onTap: onDirectPeerSelected),
            const SizedBox(height: 8),
          ],
        ] else if (showEnableDirectScan && onEnableDirectScan != null) ...[
          const SizedBox(height: 8),
          UiCard(
            variant: UiCardVariant.filled,
            padding: const EdgeInsets.all(16),
            child: Row(
              children: [
                const Icon(Icons.wifi_tethering_rounded, size: 20),
                const SizedBox(width: 12),
                Expanded(
                  child: Text(
                    'Receiver not on Wi-Fi?',
                    style: context.text.bodyMedium,
                  ),
                ),
                UiButton(
                  'Scan Direct',
                  size: UiSize.sm,
                  variant: UiButtonVariant.soft,
                  onPressed: onEnableDirectScan,
                ),
              ],
            ),
          ),
        ],
      ],
    );
  }
}

class _LanDeviceTile extends StatelessWidget {
  const _LanDeviceTile({required this.device, this.onTap});

  final Device device;
  final ValueChanged<Device>? onTap;

  IconData get _platformIcon => switch (device.platform) {
        'android' => Icons.phone_android_rounded,
        'ios' => Icons.phone_iphone_rounded,
        'macos' => Icons.laptop_mac_rounded,
        'windows' => Icons.laptop_windows_rounded,
        'linux' => Icons.computer_rounded,
        _ => Icons.devices_other_rounded,
      };

  @override
  Widget build(BuildContext context) {
    return UiCard(
      padding: EdgeInsets.zero,
      onTap: onTap == null ? null : () => onTap!(device),
      child: ListTile(
        leading: UiIconBox(_platformIcon, size: 42),
        title: Text(
          device.name,
          style: context.text.titleMedium,
          overflow: TextOverflow.ellipsis,
        ),
        subtitle: Text('${device.address} · Wi-Fi'),
        trailing: Row(
          mainAxisSize: MainAxisSize.min,
          children: [
            const UiStatusPill('Wi-Fi', status: UiStatus.success),
            if (onTap != null) ...[
              const SizedBox(width: 6),
              const Icon(Icons.chevron_right_rounded),
            ],
          ],
        ),
      ),
    );
  }
}

class _DirectPeerTile extends StatelessWidget {
  const _DirectPeerTile({required this.peer, this.onTap});

  final WifiDirectPeer peer;
  final ValueChanged<WifiDirectPeer>? onTap;

  @override
  Widget build(BuildContext context) {
    final subtitleParts = <String>[
      if (peer.networkName != null && peer.networkName!.isNotEmpty)
        peer.networkName!,
      if (peer.is5Ghz) '5 GHz',
      if (peer.isFileDrop)
        'FileDrop Receiver'
      else if (peer.isGroupOwner)
        'Wi-Fi Direct Group'
      else
        'Nearby Device',
    ];

    return UiCard(
      padding: EdgeInsets.zero,
      onTap: onTap == null ? null : () => onTap!(peer),
      child: ListTile(
        leading: UiIconBox(
          Icons.wifi_tethering_rounded,
          size: 42,
          status: peer.isFileDrop ? UiStatus.accent : UiStatus.neutral,
        ),
        title: Text(
          peer.deviceName,
          style: context.text.titleMedium,
          overflow: TextOverflow.ellipsis,
        ),
        subtitle: Text(
          subtitleParts.join(' · '),
          overflow: TextOverflow.ellipsis,
        ),
        trailing: Row(
          mainAxisSize: MainAxisSize.min,
          children: [
            UiStatusPill(
              peer.isFileDrop ? 'FileDrop' : 'Direct',
              status: peer.isFileDrop ? UiStatus.accent : UiStatus.neutral,
            ),
            if (onTap != null) ...[
              const SizedBox(width: 6),
              const Icon(Icons.chevron_right_rounded),
            ],
          ],
        ),
      ),
    );
  }
}
