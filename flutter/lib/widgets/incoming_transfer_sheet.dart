import 'package:flutter/material.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:theme/theme.dart';

import '../models/events.dart';
import '../providers/filedrop_providers.dart';

class IncomingTransferSheet extends ConsumerWidget {
  const IncomingTransferSheet({super.key, required this.request});

  final PairingRequestedEvent request;

  @override
  Widget build(BuildContext context, WidgetRef ref) {
    final service = ref.watch(fileDropServiceProvider);

    return SafeArea(
      child: Padding(
        padding: const EdgeInsets.fromLTRB(20, 24, 20, 20),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          children: [
            const UiIconBox(
              Icons.download_for_offline_outlined,
              size: 64,
            ),
            const SizedBox(height: 20),
            Text(
              '${request.deviceName} wants to connect',
              textAlign: TextAlign.center,
              style: context.text.titleLarge,
            ),
            const SizedBox(height: 8),
            Text(
              request.token,
              textAlign: TextAlign.center,
              style: context.text.bodyMedium?.copyWith(
                color: context.colors.textMuted,
              ),
            ),
            const SizedBox(height: 28),
            Row(
              children: [
                Expanded(
                  child: UiButton(
                    'Reject',
                    variant: UiButtonVariant.outline,
                    icon: Icons.close,
                    expand: true,
                    onPressed: () async {
                      final navigator = Navigator.of(context);
                      ref
                          .read(pairingRequestsProvider.notifier)
                          .dismiss(request.deviceId);
                      await service.rejectTransfer(request.deviceId);
                      if (navigator.mounted) navigator.pop(false);
                    },
                  ),
                ),
                const SizedBox(width: 12),
                Expanded(
                  child: UiButton(
                    'Accept',
                    icon: Icons.check,
                    expand: true,
                    onPressed: () async {
                      final navigator = Navigator.of(context);
                      ref
                          .read(pairingRequestsProvider.notifier)
                          .dismiss(request.deviceId);
                      await service.acceptTransfer(request.deviceId);
                      if (navigator.mounted) navigator.pop(true);
                    },
                  ),
                ),
              ],
            ),
          ],
        ),
      ),
    );
  }
}
