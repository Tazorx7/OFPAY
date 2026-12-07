import 'package:flutter/material.dart';
import '../core/theme.dart';
import '../state/wallet_state.dart';
import '../widgets/ofpay_alert.dart';
import '../widgets/ofpay_button.dart';
import '../widgets/ofpay_card.dart';
import '../widgets/ofpay_navbar.dart';

class SecurityScreen extends StatelessWidget {
  final WalletState walletState;
  final ValueChanged<int> onNavigate;

  const SecurityScreen({
    super.key,
    required this.walletState,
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
          padding: const EdgeInsets.symmetric(horizontal: 20, vertical: 8),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              const Text(
                'Security',
                style: TextStyle(
                  fontSize: 15,
                  fontWeight: FontWeight.bold,
                  color: OfpayColors.fg,
                ),
              ),
              const SizedBox(height: 12),
              const OfpayAlert(
                title: 'Your keys stay on this phone',
                body:
                    'The private key is kept in secure storage and is never shown.',
                icon: Icon(Icons.lock_outline),
              ),
              const SizedBox(height: 12),
              const OfpayCard(
                child: Column(
                  children: [
                    OfpayCardRow(
                      label: 'Device key',
                      value: 'Stored securely',
                    ),
                    Divider(height: 14),
                    OfpayCardRow(
                      label: 'Registered with OFPAY',
                      value: 'Yes',
                    ),
                    Divider(height: 14),
                    OfpayCardRow(
                      label: 'Allowance expires',
                      value: '5 Dec, 18:00',
                    ),
                  ],
                ),
              ),
              const SizedBox(height: 12),
              if (isExpired) ...[
                const OfpayAlert(
                  title: 'Your offline allowance has expired.',
                  body: "Request a new one when you're online.",
                  variant: OfpayAlertVariant.bad,
                  icon: Icon(Icons.warning_amber_rounded),
                ),
                const SizedBox(height: 12),
              ],
              OfpayButton(
                text: 'Report lost phone',
                variant: OfpayButtonVariant.outline,
                onPressed: () {
                  showDialog(
                    context: context,
                    builder: (ctx) => AlertDialog(
                      shape: RoundedRectangleBorder(
                        borderRadius: BorderRadius.circular(OfpayRadius.base),
                      ),
                      title: const Text(
                        'Report lost phone',
                        style: TextStyle(
                            fontSize: 15, fontWeight: FontWeight.bold),
                      ),
                      content: const Text(
                        'Reporting this phone marks device keys as revoked on the backend and closes the active offline allowance upon sync.',
                        style:
                            TextStyle(fontSize: 12, color: OfpayColors.muted),
                      ),
                      actions: [
                        TextButton(
                          onPressed: () => Navigator.pop(ctx),
                          child: const Text('Close'),
                        ),
                      ],
                    ),
                  );
                },
              ),
            ],
          ),
        ),
      ),
      bottomNavigationBar: OfpayNavBar(
        currentIndex: 2,
        onSelect: onNavigate,
      ),
    );
  }
}
