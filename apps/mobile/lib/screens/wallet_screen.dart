import 'package:flutter/material.dart';
import '../core/theme.dart';
import '../models/transaction.dart';
import '../state/wallet_state.dart';
import '../widgets/ofpay_alert.dart';
import '../widgets/ofpay_badge.dart';
import '../widgets/ofpay_button.dart';
import '../widgets/ofpay_card.dart';
import '../widgets/ofpay_navbar.dart';

class WalletScreen extends StatelessWidget {
  final WalletState walletState;
  final VoidCallback onPay;
  final VoidCallback onReceive;
  final VoidCallback onRequestAllowance;
  final ValueChanged<int> onNavigate;

  const WalletScreen({
    super.key,
    required this.walletState,
    required this.onPay,
    required this.onReceive,
    required this.onRequestAllowance,
    required this.onNavigate,
  });

  @override
  Widget build(BuildContext context) {
    final allowance = walletState.allowance;
    final isExpired = allowance.isExpired;

    return Scaffold(
      backgroundColor: OfpayColors.bgPage,
      appBar: AppBar(
        backgroundColor: OfpayColors.bgPage,
        elevation: 0,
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
            InkWell(
              onTap: walletState.toggleNetwork,
              child: Text(
                walletState.isOnline ? 'Online' : 'No network',
                style: const TextStyle(
                  color: OfpayColors.muted,
                  fontSize: 11,
                ),
              ),
            ),
          ],
        ),
      ),
      body: SafeArea(
        child: SingleChildScrollView(
          padding: const EdgeInsets.symmetric(horizontal: 18, vertical: 8),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              // Header
              Row(
                mainAxisAlignment: MainAxisAlignment.spaceBetween,
                children: [
                  const Text(
                    'Wallet',
                    style: TextStyle(
                      color: OfpayColors.muted,
                      fontSize: 12,
                    ),
                  ),
                  if (!walletState.isOnline)
                    const OfpayBadge(
                      label: 'Offline mode',
                      variant: OfpayBadgeVariant.secondary,
                      icon: Icon(Icons.wifi_off,
                          size: 10, color: OfpayColors.muted),
                    ),
                ],
              ),
              const SizedBox(height: 2),
              Text(
                walletState.userName,
                style: const TextStyle(
                  fontSize: 15,
                  fontWeight: FontWeight.bold,
                  color: OfpayColors.fg,
                ),
              ),
              const SizedBox(height: 12),

              // Wallet balance card
              OfpayCard(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    const Text(
                      'Wallet balance',
                      style: TextStyle(
                        fontSize: 11,
                        color: OfpayColors.muted,
                      ),
                    ),
                    const SizedBox(height: 4),
                    Text(
                      walletState.walletBalance.formatGhs(),
                      style: const TextStyle(
                        fontSize: 20,
                        fontWeight: FontWeight.bold,
                        color: OfpayColors.fg,
                        letterSpacing: -0.4,
                      ),
                    ),
                  ],
                ),
              ),
              const SizedBox(height: 10),

              // Available to spend offline card
              OfpayCard(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Row(
                      mainAxisAlignment: MainAxisAlignment.spaceBetween,
                      children: [
                        const Text(
                          'Available to spend offline',
                          style: TextStyle(
                            fontSize: 11,
                            color: OfpayColors.muted,
                          ),
                        ),
                        if (walletState.isOnline)
                          GestureDetector(
                            onTap: onRequestAllowance,
                            child: const Text(
                              'Request',
                              style: TextStyle(
                                fontSize: 10.5,
                                color: OfpayColors.fg,
                                fontWeight: FontWeight.w600,
                                decoration: TextDecoration.underline,
                              ),
                            ),
                          ),
                      ],
                    ),
                    const SizedBox(height: 4),
                    Text(
                      allowance.availableAmount.formatGhs(),
                      style: const TextStyle(
                        fontSize: 17,
                        fontWeight: FontWeight.bold,
                        color: OfpayColors.fg,
                        letterSpacing: -0.3,
                      ),
                    ),
                    const SizedBox(height: 8),
                    OfpayProgress(
                      fraction: allowance.remainingFraction,
                    ),
                    const SizedBox(height: 6),
                    Text(
                      'Of ${allowance.maxAmount.formatGhs()}. Expires 5 Dec, 18:00.',
                      style: const TextStyle(
                        fontSize: 9.5,
                        color: OfpayColors.muted,
                      ),
                    ),
                  ],
                ),
              ),

              if (isExpired) ...[
                const SizedBox(height: 10),
                const OfpayAlert(
                  title: 'Your offline allowance has expired.',
                  body: "Request a new one when you're online.",
                  variant: OfpayAlertVariant.bad,
                  icon: Icon(Icons.warning_amber_rounded),
                ),
              ],

              const SizedBox(height: 12),

              // Action buttons
              Row(
                children: [
                  Expanded(
                    child: OfpayButton(
                      text: 'Pay',
                      icon: const Icon(Icons.arrow_outward, size: 14),
                      onPressed: onPay,
                    ),
                  ),
                  const SizedBox(width: 10),
                  Expanded(
                    child: OfpayButton(
                      text: 'Receive',
                      variant: OfpayButtonVariant.outline,
                      icon: const Icon(Icons.south_west, size: 14),
                      onPressed: onReceive,
                    ),
                  ),
                ],
              ),

              const SizedBox(height: 18),

              // Recent activity
              Row(
                mainAxisAlignment: MainAxisAlignment.spaceBetween,
                children: [
                  const Text(
                    'Recent activity',
                    style: TextStyle(
                      fontSize: 12,
                      fontWeight: FontWeight.bold,
                      color: OfpayColors.fg,
                    ),
                  ),
                  GestureDetector(
                    onTap: () => onNavigate(1),
                    child: const Text(
                      'View all',
                      style: TextStyle(
                        fontSize: 10.5,
                        color: OfpayColors.muted,
                      ),
                    ),
                  ),
                ],
              ),
              const SizedBox(height: 8),

              // Transactions list
              ...walletState.transactions.take(3).map((tx) => _buildTxRow(tx)),
            ],
          ),
        ),
      ),
      bottomNavigationBar: OfpayNavBar(
        currentIndex: 0,
        onSelect: onNavigate,
      ),
    );
  }

  Widget _buildTxRow(Transaction tx) {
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
      padding: const EdgeInsets.symmetric(vertical: 6),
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
          const SizedBox(width: 8),
          Expanded(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Text(
                  tx.displayCounterparty,
                  style: const TextStyle(
                    fontSize: 11.5,
                    fontWeight: FontWeight.w600,
                    color: OfpayColors.fg,
                  ),
                ),
                Text(
                  tx.isOutgoing ? 'Today, 8:52' : 'Mon',
                  style: const TextStyle(
                    fontSize: 9.5,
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
                  fontSize: 11.5,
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
}
