import 'package:flutter/material.dart';

import '../core/theme.dart';
import '../models/qr_payload.dart';
import '../state/wallet_state.dart';
import '../widgets/ofpay_alert.dart';
import '../widgets/ofpay_button.dart';
import '../widgets/ofpay_card.dart';
import '../widgets/ofpay_qr_view.dart';

class ReceiveScreen extends StatelessWidget {
  final WalletState walletState;
  final VoidCallback onScanPaymentCode;
  final VoidCallback onCancel;

  const ReceiveScreen({
    super.key,
    required this.walletState,
    required this.onScanPaymentCode,
    required this.onCancel,
  });

  @override
  Widget build(BuildContext context) {
    // The wallet card is the signed `OFPAYW1` payload built after enrolment.
    // The legacy unsigned `OFPAY_RECV:` fallback is only allowed in explicit
    // demo mode; a production build shows why no signed card exists instead of
    // publishing an unauthenticated QR.
    final signedCard = walletState.walletCard;
    final unsignedDemoCard = walletState.demoMode
        ? RecipientQrPayload(
            walletId: walletState.walletId ?? '',
            deviceId: walletState.deviceId,
            recipientName: walletState.userName,
          )
        : null;
    final payload = signedCard ?? unsignedDemoCard;

    return Scaffold(
      backgroundColor: OfpayColors.bgPage,
      appBar: AppBar(
        backgroundColor: OfpayColors.bgPage,
        elevation: 0,
        leading: IconButton(
          icon: const Icon(Icons.arrow_back, color: OfpayColors.fg, size: 20),
          onPressed: onCancel,
        ),
      ),
      body: SafeArea(
        child: Padding(
          padding: const EdgeInsets.symmetric(horizontal: 20, vertical: 8),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              const Text(
                'Receive',
                style: TextStyle(
                  fontSize: 15,
                  fontWeight: FontWeight.bold,
                  color: OfpayColors.fg,
                ),
              ),
              const SizedBox(height: 2),
              const Text(
                'Ask the sender to scan this code.',
                style: TextStyle(fontSize: 11, color: OfpayColors.muted),
              ),
              const SizedBox(height: 16),

              // QR Code Card (signed card or demo-only unsigned fallback)
              if (payload != null)
                OfpayCard(
                  padding: const EdgeInsets.symmetric(
                    vertical: 20,
                    horizontal: 16,
                  ),
                  child: Column(
                    children: [
                      Center(
                        child: OfpayQrView(
                          qrHex: payload.qrHex,
                          fallbackData: payload.encode(),
                          size: 220,
                        ),
                      ),
                      const SizedBox(height: 12),
                      Text(
                        walletState.userName,
                        style: const TextStyle(
                          fontSize: 13,
                          fontWeight: FontWeight.bold,
                          color: OfpayColors.fg,
                        ),
                      ),
                      const SizedBox(height: 2),
                      Text(
                        payload.shortenedId,
                        style: const TextStyle(
                          fontFamily: 'monospace',
                          fontSize: 10,
                          color: OfpayColors.muted,
                        ),
                      ),
                    ],
                  ),
                )
              else
                OfpayAlert(
                  title: 'Wallet code unavailable',
                  body: walletState.walletCardError ??
                      'This device is not enrolled yet. Connect to OFPAY to create a signed wallet code.',
                  variant: OfpayAlertVariant.bad,
                  icon: const Icon(Icons.lock_outline),
                ),
              const SizedBox(height: 12),

              const Text(
                'After the sender confirms, scan their payment code.',
                style: TextStyle(
                  fontSize: 11,
                  color: OfpayColors.muted,
                  height: 1.3,
                ),
                textAlign: TextAlign.center,
              ),

              const Spacer(),
              OfpayButton(
                text: 'Scan payment code',
                onPressed: onScanPaymentCode,
              ),
              const SizedBox(height: 8),
              OfpayButton(
                text: 'Cancel',
                variant: OfpayButtonVariant.ghost,
                onPressed: onCancel,
              ),
            ],
          ),
        ),
      ),
    );
  }
}
