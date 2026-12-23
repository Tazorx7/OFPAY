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
    final isExpired = walletState.isExpired;
    final isEnrolled = walletState.isDeviceEnrolled;
    final expiryLabel = walletState.hasAllowance
        ? walletState.allowanceExpiryLabel
        : 'No active allowance';

    return Scaffold(
      backgroundColor: OfpayColors.bgPage,
      body: SafeArea(
        child: Padding(
          padding: const EdgeInsets.symmetric(horizontal: 20, vertical: 8),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              const SizedBox(height: 4),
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
                    'The device key is kept in this phone\'s secure storage and is never sent to OFPAY or shown in a QR code.',
                icon: Icon(Icons.lock_outline),
              ),
              const SizedBox(height: 12),
              OfpayCard(
                child: Column(
                  children: [
                    OfpayCardRow(
                      label: 'Device key',
                      value: isEnrolled ? 'Stored securely' : 'Not enrolled',
                    ),
                    const Divider(height: 14),
                    OfpayCardRow(
                      label: 'Registered with OFPAY',
                      value: isEnrolled ? 'Yes' : 'No',
                    ),
                    const Divider(height: 14),
                    OfpayCardRow(
                      label: 'Allowance expires',
                      value: expiryLabel,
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
                  final deviceId = walletState.deviceId;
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
                      content: Column(
                        mainAxisSize: MainAxisSize.min,
                        crossAxisAlignment: CrossAxisAlignment.start,
                        children: [
                          const Text(
                            'This build has no self-service revocation. Contact an OFPAY admin and give them your device ID so they can revoke this device\'s key. A revoked key can no longer sign payments accepted by OFPAY.',
                            style: TextStyle(
                                fontSize: 12,
                                color: OfpayColors.muted,
                                height: 1.35),
                          ),
                          const SizedBox(height: 12),
                          SelectableText(
                            deviceId.isEmpty
                                ? 'Device ID: not enrolled'
                                : 'Device ID: $deviceId',
                            style: const TextStyle(
                              fontFamily: 'monospace',
                              fontSize: 11,
                              color: OfpayColors.fg,
                            ),
                          ),
                        ],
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
