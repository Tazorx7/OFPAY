import 'package:flutter/material.dart';
import '../core/theme.dart';
import '../models/qr_payload.dart';
import '../state/wallet_state.dart';
import '../widgets/ofpay_alert.dart';
import '../widgets/ofpay_button.dart';
import '../widgets/ofpay_card.dart';

class CheckPaymentScreen extends StatefulWidget {
  final WalletState walletState;
  final PaymentQrPayload payload;
  final VoidCallback onAccepted;
  final VoidCallback onDeclined;

  const CheckPaymentScreen({
    super.key,
    required this.walletState,
    required this.payload,
    required this.onAccepted,
    required this.onDeclined,
  });

  @override
  State<CheckPaymentScreen> createState() => _CheckPaymentScreenState();
}

class _CheckPaymentScreenState extends State<CheckPaymentScreen> {
  late ReceiverVerificationResult _verificationResult;

  @override
  void initState() {
    super.initState();
    _verificationResult =
        widget.walletState.verifyIncomingPayment(widget.payload);
  }

  void _handleAccept() {
    if (_verificationResult.allPassed) {
      widget.walletState.acceptIncomingPayment(widget.payload);
      widget.onAccepted();
    }
  }

  @override
  Widget build(BuildContext context) {
    final allPassed = _verificationResult.allPassed;
    final payload = widget.payload;

    return Scaffold(
      backgroundColor: OfpayColors.bgPage,
      appBar: AppBar(
        backgroundColor: OfpayColors.bgPage,
        elevation: 0,
        leading: IconButton(
          icon: const Icon(Icons.arrow_back, color: OfpayColors.fg, size: 20),
          onPressed: widget.onDeclined,
        ),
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
              widget.walletState.isOnline ? 'Online' : 'No network',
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
                'Check payment',
                style: TextStyle(
                  fontSize: 15,
                  fontWeight: FontWeight.bold,
                  color: OfpayColors.fg,
                ),
              ),
              const SizedBox(height: 2),
              Text(
                '${payload.amount.formatGhs()} from ${payload.senderName}',
                style: const TextStyle(
                  fontSize: 11,
                  color: OfpayColors.muted,
                ),
              ),
              const SizedBox(height: 14),

              // Alert based on checks
              if (allPassed)
                const OfpayAlert(
                  title: 'Checked on this phone. Safe to accept.',
                  variant: OfpayAlertVariant.ok,
                  icon: Icon(Icons.lock_outline),
                )
              else
                OfpayAlert(
                  title: "Don't accept this payment",
                  body: _verificationResult.firstFailureMessage ??
                      'One or more security checks failed.',
                  variant: OfpayAlertVariant.bad,
                  icon: const Icon(Icons.cancel_outlined),
                ),
              const SizedBox(height: 12),

              // 4 Checks Card
              OfpayCard(
                child: Column(
                  children: [
                    _buildCheckRow(
                      passed: _verificationResult.signatureValid,
                      label: 'Signature is valid',
                    ),
                    const Divider(height: 14),
                    _buildCheckRow(
                      passed: _verificationResult.allowanceGenuineAndNotExpired,
                      label:
                          'Sender’s allowance is genuine and has not expired',
                    ),
                    const Divider(height: 14),
                    _buildCheckRow(
                      passed: _verificationResult.amountWithinAllowance,
                      label: 'Amount is within sender’s allowance',
                    ),
                    const Divider(height: 14),
                    _buildCheckRow(
                      passed: _verificationResult.notSeenBefore,
                      label: 'Not seen on this phone before',
                    ),
                  ],
                ),
              ),
              const SizedBox(height: 12),

              const Text(
                'You’ll see this payment as Pending until it is confirmed.',
                style: TextStyle(
                  fontSize: 11,
                  color: OfpayColors.muted,
                  height: 1.3,
                ),
              ),

              const Spacer(),
              if (allPassed) ...[
                OfpayButton(
                  text: 'Accept ${payload.amount.formatGhs()}',
                  onPressed: _handleAccept,
                ),
                const SizedBox(height: 8),
              ],
              OfpayButton(
                text: 'Decline',
                variant: OfpayButtonVariant.ghost,
                onPressed: widget.onDeclined,
              ),
              const SizedBox(height: 8),
            ],
          ),
        ),
      ),
    );
  }

  Widget _buildCheckRow({required bool passed, required String label}) {
    return Row(
      children: [
        Icon(
          passed ? Icons.check_circle : Icons.cancel,
          size: 15,
          color: passed ? OfpayColors.greenFg : OfpayColors.redFg,
        ),
        const SizedBox(width: 8),
        Expanded(
          child: Text(
            label,
            style: TextStyle(
              fontSize: 11,
              fontWeight: FontWeight.w500,
              color: passed ? OfpayColors.fg : OfpayColors.redFg,
            ),
          ),
        ),
      ],
    );
  }
}
