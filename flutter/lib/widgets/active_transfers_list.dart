import 'package:flutter/material.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:theme/theme.dart';

import '../models/transfer.dart';
import '../providers/filedrop_providers.dart';
import '../services/filedrop_ffi_service.dart';

class ActiveTransfersList extends ConsumerWidget {
  const ActiveTransfersList({super.key});

  @override
  Widget build(BuildContext context, WidgetRef ref) {
    final transfers = ref.watch(activeTransfersProvider).values.toList();
    final service = ref.watch(fileDropServiceProvider);

    if (transfers.isEmpty) {
      return const Center(
        child: UiEmptyState(
          icon: Icons.swap_vert_rounded,
          title: 'Connected',
          message: 'Tap Send files below or wait for incoming files.',
        ),
      );
    }

    return ListView.separated(
      padding: const EdgeInsets.all(16),
      itemCount: transfers.length,
      separatorBuilder: (_, _) => const SizedBox(height: 12),
      itemBuilder: (context, i) =>
          _TransferCard(progress: transfers[i], service: service),
    );
  }
}

class _TransferCard extends StatelessWidget {
  const _TransferCard({required this.progress, required this.service});

  final TransferProgress progress;
  final FileDropFfiService service;

  String _formatRate(double bytesPerSec) {
    if (bytesPerSec < 1024) return '${bytesPerSec.toStringAsFixed(0)} B/s';
    if (bytesPerSec < 1024 * 1024) {
      return '${(bytesPerSec / 1024).toStringAsFixed(1)} KB/s';
    }
    return '${(bytesPerSec / (1024 * 1024)).toStringAsFixed(1)} MB/s';
  }

  String _formatBytes(int bytes) {
    if (bytes < 1024) return '$bytes B';
    if (bytes < 1024 * 1024) return '${(bytes / 1024).toStringAsFixed(1)} KB';
    if (bytes < 1024 * 1024 * 1024) {
      return '${(bytes / (1024 * 1024)).toStringAsFixed(1)} MB';
    }
    return '${(bytes / (1024 * 1024 * 1024)).toStringAsFixed(2)} GB';
  }

  String _formatEta(TransferProgress p) {
    if (p.bytesPerSec <= 0) return '';
    final remaining = p.totalBytes - p.bytesTransferred;
    if (remaining <= 0) return '';
    final seconds = remaining / p.bytesPerSec;
    if (seconds < 60) return ' · ${seconds.toStringAsFixed(0)}s left';
    final minutes = seconds / 60;
    return ' · ${minutes.toStringAsFixed(0)}m left';
  }

  @override
  Widget build(BuildContext context) {
    final isPaused = progress.status == TransferStatus.paused;
    final isDone = progress.status == TransferStatus.completed;
    final isFailed = progress.status == TransferStatus.failed;
    final isCancelled = progress.status == TransferStatus.cancelled;

    final statusLabel = isDone
        ? (progress.outgoing
            ? 'Sent'
            : (progress.exportedPath != null
                ? 'Saved to Downloads/FileDrop'
                : 'Received'))
        : isCancelled
            ? 'Cancelled'
            : isFailed
                ? (progress.error ?? 'Failed')
                : isPaused
                    ? 'Paused'
                    : '${_formatRate(progress.bytesPerSec)}${_formatEta(progress)}';

    return UiCard(
      padding: const EdgeInsets.all(16),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Row(
            children: [
              UiIconBox(
                progress.outgoing
                    ? Icons.arrow_upward_rounded
                    : Icons.arrow_downward_rounded,
                size: 32,
                status: isFailed
                    ? UiStatus.danger
                    : isDone
                        ? UiStatus.success
                        : UiStatus.accent,
              ),
              const SizedBox(width: 12),
              Expanded(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text(
                      progress.fileName,
                      style: context.text.titleMedium,
                      overflow: TextOverflow.ellipsis,
                    ),
                    Text(
                      progress.outgoing ? 'Sending' : 'Receiving',
                      style: context.text.bodySmall?.copyWith(
                        color: context.colors.textMuted,
                      ),
                    ),
                  ],
                ),
              ),
            ],
          ),
          const SizedBox(height: 12),
          UiProgressBar(
            progress.totalBytes == 0 ? null : (progress.percent / 100),
            status: isFailed
                ? UiStatus.danger
                : isDone
                    ? UiStatus.success
                    : UiStatus.accent,
            height: 8,
          ),
          const SizedBox(height: 8),
          Row(
            mainAxisAlignment: MainAxisAlignment.spaceBetween,
            children: [
              Flexible(
                child: Text(
                  '${progress.percent.toStringAsFixed(0)}% · '
                  '${_formatBytes(progress.bytesTransferred)} / ${_formatBytes(progress.totalBytes)}',
                  style: context.text.bodyMedium,
                  overflow: TextOverflow.ellipsis,
                ),
              ),
              const SizedBox(width: 8),
              Flexible(
                child: Text(
                  statusLabel,
                  style: context.text.bodyMedium?.copyWith(
                    color: isFailed
                        ? context.colors.danger
                        : isDone
                            ? context.colors.success
                            : null,
                  ),
                  overflow: TextOverflow.ellipsis,
                  textAlign: TextAlign.end,
                ),
              ),
            ],
          ),
          if (!isDone && !isFailed && !isCancelled) ...[
            const SizedBox(height: 8),
            Row(
              mainAxisAlignment: MainAxisAlignment.end,
              children: [
                UiButton(
                  isPaused ? 'Resume' : 'Pause',
                  size: UiSize.sm,
                  variant: UiButtonVariant.ghost,
                  icon: isPaused ? Icons.play_arrow_rounded : Icons.pause_rounded,
                  onPressed: () => isPaused
                      ? service.resumeTransfer(progress.transferId)
                      : service.pauseTransfer(progress.transferId),
                ),
                const SizedBox(width: 4),
                UiButton(
                  'Cancel',
                  size: UiSize.sm,
                  variant: UiButtonVariant.ghost,
                  icon: Icons.close_rounded,
                  onPressed: () => service.cancelTransfer(progress.transferId),
                ),
              ],
            ),
          ],
        ],
      ),
    );
  }
}
