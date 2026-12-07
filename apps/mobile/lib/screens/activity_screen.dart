import 'package:flutter/material.dart';
import '../core/theme.dart';
import '../models/transaction.dart';
import '../state/wallet_state.dart';
import '../widgets/ofpay_alert.dart';
import '../widgets/ofpay_badge.dart';
import '../widgets/ofpay_navbar.dart';

class ActivityScreen extends StatelessWidget {
  final WalletState walletState;
  final ValueChanged<int> onNavigate;

  const ActivityScreen({
    super.key,
    required this.walletState,
    required this.onNavigate,
  });

  @override
  Widget build(BuildContext context) {
    final transactions = walletState.transactions;

    return Scaffold(
      backgroundColor: OfpayColors.bgPage,
      appBar: AppBar(
        backgroundColor: OfpayColors.bgPage,
        elevation: 0,
        automaticallyImplyLeading: false,
        title: Row(
          children: [
            const Text(
              '9:41',
              style: TextStyle(
                color: OfpayColors.fg,
                fontSize: 12,
                fontWeight: FontWeight.bold,
              ),
            ),
            const Spacer(),
            Text(
              walletState.isOnline ? 'Online' : 'No network',
              style: const TextStyle(
                color: OfpayColors.muted,
                fontSize: 11,
              ),
            ),
          ],
        ),
      ),
      body: SafeArea(
        child: Padding(
          padding: const EdgeInsets.symmetric(horizontal: 18, vertical: 8),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              const Text(
                'Activity',
                style: TextStyle(
                  fontSize: 15,
                  fontWeight: FontWeight.bold,
                  color: OfpayColors.fg,
                ),
              ),
              const SizedBox(height: 10),
              const OfpayAlert(
                title: 'Pending is not final',
                body: 'A pending payment is final once it is confirmed.',
                icon: Icon(Icons.info_outline),
              ),
              const SizedBox(height: 14),
              Expanded(
                child: transactions.isEmpty
                    ? const Center(
                        child: Text(
                          'No payments yet. Tap Pay to send your first one.',
                          style: TextStyle(
                            fontSize: 12,
                            color: OfpayColors.muted,
                          ),
                          textAlign: TextAlign.center,
                        ),
                      )
                    : ListView.separated(
                        itemCount: transactions.length,
                        separatorBuilder: (_, __) => const Divider(
                          color: OfpayColors.border,
                          height: 12,
                          thickness: 0.6,
                        ),
                        itemBuilder: (context, index) {
                          final tx = transactions[index];
                          return _buildTxItem(tx);
                        },
                      ),
              ),
            ],
          ),
        ),
      ),
      bottomNavigationBar: OfpayNavBar(
        currentIndex: 1,
        onSelect: onNavigate,
      ),
    );
  }

  Widget _buildTxItem(Transaction tx) {
    OfpayBadgeVariant badgeVariant;
    switch (tx.uiStatus) {
      case UiTransactionStatus.confirmed:
        badgeVariant = OfpayBadgeVariant.confirmed;
        break;
      case UiTransactionStatus.pending:
        badgeVariant = OfpayBadgeVariant.pending;
        break;
      case UiTransactionStatus.rejected:
      case UiTransactionStatus.conflict:
        badgeVariant = OfpayBadgeVariant.rejected;
        break;
      case UiTransactionStatus.expired:
      case UiTransactionStatus.underReview:
        badgeVariant = OfpayBadgeVariant.outline;
        break;
    }

    return Padding(
      padding: const EdgeInsets.symmetric(vertical: 4),
      child: Row(
        children: [
          CircleAvatar(
            radius: 14,
            backgroundColor: OfpayColors.mutedBg,
            child: Text(
              tx.displayInitials,
              style: const TextStyle(
                fontSize: 9.5,
                fontWeight: FontWeight.w600,
                color: OfpayColors.fg,
              ),
            ),
          ),
          const SizedBox(width: 10),
          Expanded(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Text(
                  tx.displayCounterparty,
                  style: const TextStyle(
                    fontSize: 12,
                    fontWeight: FontWeight.w600,
                    color: OfpayColors.fg,
                  ),
                ),
                Text(
                  _formatDate(tx.timestamp),
                  style: const TextStyle(
                    fontSize: 10,
                    color: OfpayColors.muted,
                  ),
                ),
              ],
            ),
          ),
          Column(
            crossAxisAlignment: CrossAxisAlignment.end,
            children: [
              Text(
                tx.formattedSignedAmount,
                style: const TextStyle(
                  fontSize: 12,
                  fontWeight: FontWeight.bold,
                  color: OfpayColors.fg,
                ),
              ),
              const SizedBox(height: 2),
              OfpayBadge(
                label: tx.uiStatusLabel,
                variant: badgeVariant,
              ),
            ],
          ),
        ],
      ),
    );
  }

  String _formatDate(DateTime dt) {
    final now = DateTime.now();
    final diff = now.difference(dt);
    if (diff.inDays == 0) {
      return 'Today, ${dt.hour}:${dt.minute.toString().padLeft(2, '0')}';
    } else if (diff.inDays == 1) {
      return 'Yesterday';
    } else {
      const weekdays = ['Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat', 'Sun'];
      return weekdays[dt.weekday - 1];
    }
  }
}
