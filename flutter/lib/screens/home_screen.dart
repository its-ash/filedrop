import 'package:file_picker/file_picker.dart';
import 'package:flutter/material.dart';
import 'package:flutter/services.dart' show Clipboard, ClipboardData;
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:theme/theme.dart';

import '../models/transfer.dart';
import '../providers/filedrop_providers.dart';
import '../widgets/active_transfers_list.dart';
import '../widgets/file_picker_body.dart';
import '../widgets/nearby_devices_body.dart';
import 'settings_screen.dart';
import 'transfer_history_screen.dart';

class HomeScreen extends ConsumerWidget {
  const HomeScreen({super.key});

  @override
  Widget build(BuildContext context, WidgetRef ref) {
    final stage = ref.watch(homeFlowProvider.select((s) => s.stage));
    final hasActiveTransfers = ref.watch(activeTransfersProvider).isNotEmpty;

    if (stage == HomeFlowStage.connected || hasActiveTransfers) {
      return const _ConnectedTransfersView();
    }

    return switch (stage) {
      HomeFlowStage.idle => const _IdleView(),
      HomeFlowStage.filePicker => const _FilePickerView(),
      HomeFlowStage.deviceSelectSend => const _DeviceSelectSendView(),
      HomeFlowStage.receiveMode => const _ReceiveModeView(),
      HomeFlowStage.connected => const _ConnectedTransfersView(),
    };
  }
}

class _ConnectedTransfersView extends ConsumerWidget {
  const _ConnectedTransfersView();

  Future<void> _pickAndSendMore(BuildContext context, WidgetRef ref) async {
    final picked = await FilePicker.pickFiles();
    final paths = picked.map((f) => f.path).whereType<String>().toList();
    if (paths.isEmpty) return;
    try {
      await ref.read(homeFlowProvider.notifier).sendMoreFiles(paths);
    } catch (e) {
      if (context.mounted) {
        context.showSnack('Failed to send files: $e', status: UiStatus.danger);
      }
    }
  }

  @override
  Widget build(BuildContext context, WidgetRef ref) {
    final flowState = ref.watch(homeFlowProvider);
    final flow = ref.read(homeFlowProvider.notifier);
    final transfers = ref.watch(activeTransfersProvider).values;
    final hasFinished = transfers.any(
      (t) =>
          t.status == TransferStatus.completed ||
          t.status == TransferStatus.failed ||
          t.status == TransferStatus.cancelled,
    );
    final peer = flowState.connectedPeer;
    final transportLabel = switch (flowState.activeTransport) {
      TransferTransport.wifi => 'Wi-Fi',
      TransferTransport.direct =>
        flowState.activeIs5Ghz ? 'Wi-Fi Direct · 5 GHz' : 'Wi-Fi Direct',
      null => 'Connected',
    };

    return PopScope(
      canPop: false,
      onPopInvokedWithResult: (didPop, _) {
        if (!didPop) flow.disconnect();
      },
      child: Scaffold(
        appBar: UiAppBar(
          title: 'Connected',
          back: false,
          actions: [
            if (hasFinished)
              UiButton(
                'Clear',
                variant: UiButtonVariant.ghost,
                size: UiSize.sm,
                onPressed: () =>
                    ref.read(activeTransfersProvider.notifier).clearFinished(),
              ),
            UiButton(
              'Disconnect',
              variant: UiButtonVariant.ghost,
              size: UiSize.sm,
              onPressed: flow.disconnect,
            ),
          ],
        ),
        body: Column(
          children: [
            if (peer != null)
              Padding(
                padding: const EdgeInsets.fromLTRB(16, 12, 16, 4),
                child: UiCard(
                  variant: UiCardVariant.filled,
                  padding: const EdgeInsets.symmetric(
                    horizontal: 16,
                    vertical: 12,
                  ),
                  child: Row(
                    children: [
                      UiIconBox(
                        flowState.activeTransport == TransferTransport.direct
                            ? Icons.wifi_tethering_rounded
                            : Icons.wifi_rounded,
                        size: 40,
                        status: UiStatus.success,
                      ),
                      const SizedBox(width: 12),
                      Expanded(
                        child: Column(
                          crossAxisAlignment: CrossAxisAlignment.start,
                          children: [
                            Text(
                              peer.name,
                              style: context.text.titleMedium,
                              overflow: TextOverflow.ellipsis,
                            ),
                            Text(
                              peer.address,
                              style: context.text.bodySmall?.copyWith(
                                color: context.colors.textMuted,
                              ),
                            ),
                          ],
                        ),
                      ),
                      UiStatusPill(
                        transportLabel,
                        status: UiStatus.success,
                        pulse: true,
                      ),
                    ],
                  ),
                ),
              ),
            const Expanded(child: ActiveTransfersList()),
            if (peer != null && peer.port > 0)
              SafeArea(
                top: false,
                child: Padding(
                  padding: const EdgeInsets.fromLTRB(16, 8, 16, 16),
                  child: UiButton(
                    'Send files to ${peer.name}',
                    icon: Icons.upload_rounded,
                    expand: true,
                    size: UiSize.lg,
                    onPressed: () => _pickAndSendMore(context, ref),
                  ),
                ),
              ),
          ],
        ),
      ),
    );
  }
}

class _IdleView extends ConsumerWidget {
  const _IdleView();

  @override
  Widget build(BuildContext context, WidgetRef ref) {
    final flow = ref.read(homeFlowProvider.notifier);
    return Scaffold(
      appBar: UiAppBar(
        title: 'FileDrop',
        back: false,
        actions: [
          UiIconButton(
            Icons.history,
            tooltip: 'History',
            onPressed: () => Navigator.of(context).push(
              MaterialPageRoute<void>(
                builder: (_) => const Scaffold(body: TransferHistoryScreen()),
              ),
            ),
          ),
          UiIconButton(
            Icons.settings_outlined,
            tooltip: 'Settings',
            onPressed: () => Navigator.of(context).push(
              MaterialPageRoute<void>(builder: (_) => const SettingsScreen()),
            ),
          ),
        ],
      ),
      body: SafeArea(
        child: Padding(
          padding: const EdgeInsets.all(20),
          child: Column(
            children: [
              Expanded(
                child: _ChoiceCard(
                  icon: Icons.upload_rounded,
                  title: 'Send',
                  subtitle: 'Pick files first, then choose a nearby device or network',
                  onTap: flow.startSend,
                ),
              ),
              const SizedBox(height: 16),
              Expanded(
                child: _ChoiceCard(
                  icon: Icons.download_rounded,
                  title: 'Receive',
                  subtitle: 'Uses Wi-Fi server when connected, or Wi-Fi Direct automatically',
                  onTap: flow.startReceive,
                ),
              ),
            ],
          ),
        ),
      ),
    );
  }
}

class _ChoiceCard extends StatelessWidget {
  const _ChoiceCard({
    required this.icon,
    required this.title,
    required this.subtitle,
    required this.onTap,
  });

  final IconData icon;
  final String title;
  final String subtitle;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) {
    return SizedBox.expand(
      child: UiCard(
        onTap: onTap,
        padding: const EdgeInsets.all(24),
        child: Column(
          mainAxisAlignment: MainAxisAlignment.center,
          children: [
            UiIconBox(icon, size: 72),
            const SizedBox(height: 20),
            Text(title, style: context.text.headlineMedium),
            const SizedBox(height: 8),
            Text(
              subtitle,
              textAlign: TextAlign.center,
              style: context.text.bodyMedium,
            ),
          ],
        ),
      ),
    );
  }
}

class _FlowScaffold extends ConsumerWidget {
  const _FlowScaffold({
    required this.title,
    required this.body,
    this.actions,
  });

  final String title;
  final Widget body;
  final List<Widget>? actions;

  @override
  Widget build(BuildContext context, WidgetRef ref) {
    final flow = ref.read(homeFlowProvider.notifier);
    return PopScope(
      canPop: false,
      onPopInvokedWithResult: (didPop, _) {
        if (!didPop) flow.back();
      },
      child: Scaffold(
        appBar: UiAppBar(
          title: title,
          onBack: flow.back,
          actions: actions ?? const [],
        ),
        body: body,
      ),
    );
  }
}

class _TransportLine extends StatelessWidget {
  const _TransportLine(this.transport, {this.detail});

  final TransferTransport? transport;
  final String? detail;

  @override
  Widget build(BuildContext context) {
    final (icon, text) = switch (transport) {
      TransferTransport.wifi => (
          Icons.wifi_rounded,
          detail ?? 'Scanning Wi-Fi & nearby networks',
        ),
      TransferTransport.direct => (
          Icons.wifi_tethering_rounded,
          detail ?? 'Using Wi-Fi Direct (no Wi-Fi network)',
        ),
      null => (Icons.sync_rounded, 'Checking connection…'),
    };
    return Padding(
      padding: const EdgeInsets.symmetric(horizontal: 20, vertical: 12),
      child: Row(
        children: [
          Icon(icon, size: 18, color: context.colors.accent),
          const SizedBox(width: 8),
          Expanded(child: Text(text, style: context.text.bodyMedium)),
        ],
      ),
    );
  }
}

class _FilePickerView extends ConsumerWidget {
  const _FilePickerView();

  @override
  Widget build(BuildContext context, WidgetRef ref) {
    return _FlowScaffold(
      title: 'Select Files',
      body: FilePickerBody(
        onContinue: (paths) =>
            ref.read(homeFlowProvider.notifier).filesPicked(paths),
      ),
    );
  }
}

class _DeviceSelectSendView extends ConsumerWidget {
  const _DeviceSelectSendView();

  @override
  Widget build(BuildContext context, WidgetRef ref) {
    final send = ref.watch(homeFlowProvider.select((s) => s.send));
    final fileCount = ref.watch(homeFlowProvider.select((s) => s.filePaths.length));
    final flow = ref.read(homeFlowProvider.notifier);

    final Widget content = switch (send.stage) {
      SendLinkStage.checking => const _BusyBody('Scanning nearby networks…'),
      SendLinkStage.needWifi => _TurnOnWifiBody(
          onOpen: flow.openWifiPanel,
          onRetry: flow.retry,
        ),
      SendLinkStage.connecting => _BusyBody(
          send.connectingDetail ??
              'Connecting to ${send.connectingName ?? 'device'}…',
        ),
      SendLinkStage.error => UiErrorState(
          title: 'Couldn\'t connect',
          message: send.errorMessage ?? 'Connection failed.',
          icon: Icons.wifi_tethering_error_rounded,
          onRetry: flow.retry,
        ),
      SendLinkStage.ready => NearbyDevicesBody(
          onDeviceSelected: flow.selectLanDevice,
          onDirectPeerSelected: flow.selectDirectPeer,
          showEnableDirectScan:
              send.transport == TransferTransport.wifi && !send.directScanActive,
          onEnableDirectScan: flow.enableDirectScan,
          emptyTitle: 'Looking for nearby networks…',
          emptySubtitle:
              'Ask the other person to tap Receive in FileDrop. Select their device once it appears.',
        ),
    };

    return _FlowScaffold(
      title: 'Send $fileCount file${fileCount == 1 ? '' : 's'} to',
      actions: [
        if (send.stage == SendLinkStage.ready)
          UiIconButton(
            Icons.refresh_rounded,
            tooltip: 'Rescan',
            onPressed: flow.refreshNearby,
          ),
      ],
      body: Column(
        children: [
          _TransportLine(
            send.transport,
            detail: send.transport == TransferTransport.wifi
                ? (send.directScanActive
                    ? 'Scanning Wi-Fi and Wi-Fi Direct'
                    : 'Using Wi-Fi')
                : null,
          ),
          Expanded(child: content),
        ],
      ),
    );
  }
}

class _ReceiveModeView extends ConsumerWidget {
  const _ReceiveModeView();

  @override
  Widget build(BuildContext context, WidgetRef ref) {
    final receive = ref.watch(homeFlowProvider.select((s) => s.receive));
    final flow = ref.read(homeFlowProvider.notifier);

    final Widget content = switch (receive.stage) {
      ReceiveStage.checkingLan => const _BusyBody('Checking your Wi-Fi…'),
      ReceiveStage.needWifi => _TurnOnWifiBody(
          onOpen: flow.openWifiPanel,
          onRetry: flow.retry,
        ),
      ReceiveStage.creatingGroup =>
        const _BusyBody('Starting Wi-Fi Direct…'),
      ReceiveStage.wifiDirectError => UiErrorState(
          title: 'Couldn\'t start Wi-Fi Direct',
          message: receive.errorMessage ??
              'An unknown error occurred while setting up Wi-Fi Direct.',
          icon: Icons.wifi_tethering_error_rounded,
          onRetry: flow.retry,
        ),
      ReceiveStage.waiting => _WaitingToReceiveBody(receive: receive),
    };

    final transportDetail = switch (receive.transport) {
      TransferTransport.wifi => 'Server running on Wi-Fi',
      TransferTransport.direct => receive.is5Ghz
          ? 'Wi-Fi Direct active (5 GHz high-speed)'
          : 'Wi-Fi Direct active',
      null => null,
    };

    return _FlowScaffold(
      title: 'Receive',
      body: Column(
        children: [
          _TransportLine(
            receive.stage == ReceiveStage.waiting ? receive.transport : null,
            detail: transportDetail,
          ),
          Expanded(child: content),
        ],
      ),
    );
  }
}

class _BusyBody extends StatelessWidget {
  const _BusyBody(this.message);

  final String message;

  @override
  Widget build(BuildContext context) {
    return Center(
      child: Padding(
        padding: const EdgeInsets.all(24),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          children: [
            const UiSpinner(size: 40),
            const SizedBox(height: 20),
            Text(message, textAlign: TextAlign.center),
          ],
        ),
      ),
    );
  }
}

class _TurnOnWifiBody extends StatelessWidget {
  const _TurnOnWifiBody({required this.onOpen, required this.onRetry});

  final VoidCallback onOpen;
  final VoidCallback onRetry;

  @override
  Widget build(BuildContext context) {
    return Center(
      child: Padding(
        padding: const EdgeInsets.all(24),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          children: [
            Icon(
              Icons.wifi_off_outlined,
              size: 56,
              color: context.colors.accent,
            ),
            const SizedBox(height: 20),
            Text('Turn on Wi-Fi', style: context.text.titleMedium),
            const SizedBox(height: 8),
            const Text(
              'Wi-Fi radio is off. Turn it on to use Wi-Fi or Wi-Fi Direct.',
              textAlign: TextAlign.center,
            ),
            const SizedBox(height: 24),
            UiButton('Open Wi-Fi settings', icon: Icons.wifi, onPressed: onOpen),
            const SizedBox(height: 8),
            UiButton(
              'I turned it on',
              variant: UiButtonVariant.ghost,
              onPressed: onRetry,
            ),
          ],
        ),
      ),
    );
  }
}

class _WaitingToReceiveBody extends StatelessWidget {
  const _WaitingToReceiveBody({required this.receive});

  final ReceiveState receive;

  @override
  Widget build(BuildContext context) {
    return Center(
      child: Padding(
        padding: const EdgeInsets.all(24),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          children: [
            const UiSpinner(size: 56),
            const SizedBox(height: 24),
            Text(
              'Ready to receive',
              style: context.text.titleLarge,
            ),
            const SizedBox(height: 8),
            Text(
              receive.transport == TransferTransport.direct
                  ? 'Visible to nearby senders as "${receive.deviceName ?? 'This device'}". '
                      'Keep this screen open to accept incoming files.'
                  : 'Server is live on Wi-Fi as "${receive.deviceName ?? 'This device'}". '
                      'Ask the sender to select this device.',
              textAlign: TextAlign.center,
              style: context.text.bodyMedium?.copyWith(
                color: context.colors.textMuted,
              ),
            ),
            if (receive.networkName != null || receive.address != null) ...[
              const SizedBox(height: 20),
              UiCard(
                padding: const EdgeInsets.symmetric(
                  horizontal: 16,
                  vertical: 12,
                ),
                child: Column(
                  mainAxisSize: MainAxisSize.min,
                  children: [
                    if (receive.networkName != null) ...[
                      Row(
                        mainAxisSize: MainAxisSize.min,
                        children: [
                          const Icon(Icons.wifi_tethering_rounded, size: 18),
                          const SizedBox(width: 8),
                          Text(
                            receive.networkName!,
                            style: context.text.titleSmall,
                          ),
                          if (receive.is5Ghz) ...[
                            const SizedBox(width: 8),
                            const UiStatusPill('5 GHz', status: UiStatus.success),
                          ],
                        ],
                      ),
                      if (receive.address != null) const SizedBox(height: 8),
                    ],
                    if (receive.address != null)
                      Row(
                        mainAxisSize: MainAxisSize.min,
                        children: [
                          const Icon(Icons.lan_outlined, size: 18),
                          const SizedBox(width: 8),
                          Text(
                            receive.address!,
                            style: const TextStyle(
                              fontFeatures: [FontFeature.tabularFigures()],
                            ),
                          ),
                          const SizedBox(width: 8),
                          UiIconButton(
                            Icons.copy_outlined,
                            tooltip: 'Copy address',
                            size: UiSize.sm,
                            onPressed: () => Clipboard.setData(
                              ClipboardData(text: receive.address!),
                            ),
                          ),
                        ],
                      ),
                  ],
                ),
              ),
            ],
          ],
        ),
      ),
    );
  }
}
