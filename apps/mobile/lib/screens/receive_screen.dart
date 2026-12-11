import 'package:flutter/material.dart';
import 'package:qr_flutter/qr_flutter.dart';

import '../core/theme.dart';
import '../models/qr_payload.dart';
import '../state/wallet_state.dart';
import '../widgets/ofpay_alert.dart';
import '../widgets/ofpay_button.dart';
import '../widgets/ofpay_card.dart';

enum _ReceiveState { normal, cameraDenied, unreadableCode }

class ReceiveScreen extends StatefulWidget {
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
  State<ReceiveScreen> createState() => _ReceiveScreenState();
}

class _ReceiveScreenState extends State<ReceiveScreen> {
  _ReceiveState _state = _ReceiveState.normal;

  @override
  Widget build(BuildContext context) {
    // The wallet card is the signed `OFPAYW1` payload built after enrolment;
    // the unsigned fallback only covers the pre-enrolment/demo state.
    final payload = widget.walletState.walletCard ??
        RecipientQrPayload(
          walletId: widget.walletState.walletId ?? '',
          deviceId: widget.walletState.deviceId,
          recipientName: widget.walletState.userName,
        );
    final isNormal = _state == _ReceiveState.normal;

    return Scaffold(
      backgroundColor: OfpayColors.bgPage,
      appBar: AppBar(
        backgroundColor: OfpayColors.bgPage,
        elevation: 0,
        leading: IconButton(
          icon: const Icon(Icons.arrow_back, color: OfpayColors.fg, size: 20),
          onPressed: widget.onCancel,
        ),
        title: Row(
          children: [
            const Spacer(),
            Text(
              widget.walletState.isOnline ? 'Online' : 'No network',
              style: const TextStyle(color: OfpayColors.muted, fontSize: 11),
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

              // QR Code Card
              OfpayCard(
                padding: const EdgeInsets.symmetric(
                  vertical: 20,
                  horizontal: 16,
                ),
                child: Column(
                  children: [
                    Center(
                      child: QrImageView(
                        data: payload.encode(),
                        version: QrVersions.auto,
                        size: 160,
                        backgroundColor: Colors.white,
                      ),
                    ),
                    const SizedBox(height: 12),
                    Text(
                      widget.walletState.userName,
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
              ),
              const SizedBox(height: 12),

              // Camera access denied state
              if (_state == _ReceiveState.cameraDenied) ...[
                const OfpayAlert(
                  title: 'Allow camera access to scan payment codes.',
                  variant: OfpayAlertVariant.bad,
                  icon: Icon(Icons.camera_alt_outlined),
                ),
                const SizedBox(height: 12),
              ],

              // Unreadable code state
              if (_state == _ReceiveState.unreadableCode) ...[
                const OfpayAlert(
                  title:
                      "That code isn't a valid payment code. Ask the sender to show it again.",
                  variant: OfpayAlertVariant.bad,
                  icon: Icon(Icons.qr_code_2_outlined),
                ),
                const SizedBox(height: 12),
              ],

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

              // State simulation toggles (demo only)
              if (isNormal) ...[
                Row(
                  children: [
                    Switch(
                      value: _state == _ReceiveState.cameraDenied,
                      onChanged: (_) =>
                          setState(() => _state = _ReceiveState.cameraDenied),
                    ),
                    const SizedBox(width: 8),
                    const Expanded(
                      child: Text(
                        'Simulate camera access denied',
                        style: TextStyle(
                          fontSize: 11,
                          color: OfpayColors.muted,
                        ),
                      ),
                    ),
                  ],
                ),
                const SizedBox(height: 6),
                Row(
                  children: [
                    Switch(
                      value: _state == _ReceiveState.unreadableCode,
                      onChanged: (_) =>
                          setState(() => _state = _ReceiveState.unreadableCode),
                    ),
                    const SizedBox(width: 8),
                    const Expanded(
                      child: Text(
                        'Simulate unreadable code',
                        style: TextStyle(
                          fontSize: 11,
                          color: OfpayColors.muted,
                        ),
                      ),
                    ),
                  ],
                ),
                const SizedBox(height: 12),
              ],

              OfpayButton(
                text: 'Scan payment code',
                onPressed: widget.onScanPaymentCode,
              ),
              const SizedBox(height: 8),
              OfpayButton(
                text: 'Cancel',
                variant: OfpayButtonVariant.ghost,
                onPressed: widget.onCancel,
              ),
            ],
          ),
        ),
      ),
    );
  }
}
