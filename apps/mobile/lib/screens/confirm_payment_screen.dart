import 'package:flutter/material.dart';

import '../core/currency.dart';
import '../core/theme.dart';
import '../models/qr_payload.dart';
import '../state/wallet_state.dart';
import '../widgets/ofpay_alert.dart';
import '../widgets/ofpay_button.dart';
import '../widgets/ofpay_card.dart';

class ConfirmPaymentScreen extends StatefulWidget {
  final WalletState walletState;
  final Pesewas amount;
  final RecipientQrPayload recipient;
  final void Function(PaymentQrPayload payload) onConfirmed;
  final VoidCallback onBack;

  const ConfirmPaymentScreen({
    super.key,
    required this.walletState,
    required this.amount,
    required this.recipient,
    required this.onConfirmed,
    required this.onBack,
  });

  @override
  State<ConfirmPaymentScreen> createState() => _ConfirmPaymentScreenState();
}

class _ConfirmPaymentScreenState extends State<ConfirmPaymentScreen> {
  String? _authError;
  bool _isSigning = false;

  Future<void> _handleConfirm() async {
    if (_isSigning) return;
    setState(() {
      _isSigning = true;
      _authError = null;
    });

    final PaymentQrPayload payload;
    try {
      payload = await widget.walletState.createPaymentPayload(
        recipientWallet: widget.recipient.walletId,
        recipientName: widget.recipient.recipientName,
        amount: widget.amount,
      );
    } catch (e) {
      if (!mounted) return;
      setState(() {
        _isSigning = false;
        _authError = e is StateError
            ? e.message
            : 'Could not sign this payment. Check the recipient code.';
      });
      return;
    }

    try {
      await widget.walletState.recordOutgoingPayment(
        payload,
        widget.recipient.recipientName,
      );
    } on StateError catch (e) {
      if (!mounted) return;
      setState(() {
        _isSigning = false;
        _authError = e.message;
      });
      return;
    } catch (_) {
      if (!mounted) return;
      setState(() {
        _isSigning = false;
        _authError = 'Could not save this payment. Please try again.';
      });
      return;
    }

    if (!mounted) return;
    widget.onConfirmed(payload);
  }

  @override
  Widget build(BuildContext context) {
    final remainingAfterPayment =
        widget.walletState.allowance.availableAmount - widget.amount;

    return Scaffold(
      backgroundColor: OfpayColors.bgPage,
      appBar: AppBar(
        backgroundColor: OfpayColors.bgPage,
        elevation: 0,
        leading: IconButton(
          icon: const Icon(Icons.arrow_back, color: OfpayColors.fg, size: 20),
          onPressed: widget.onBack,
        ),
      ),
      body: SafeArea(
        child: Padding(
          padding: const EdgeInsets.symmetric(horizontal: 20, vertical: 8),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              const Text(
                'Confirm payment',
                style: TextStyle(
                  fontSize: 15,
                  fontWeight: FontWeight.bold,
                  color: OfpayColors.fg,
                ),
              ),
              const SizedBox(height: 12),

              // Paying card
              OfpayCard(
                padding: const EdgeInsets.symmetric(
                  vertical: 18,
                  horizontal: 16,
                ),
                child: Column(
                  children: [
                    const Text(
                      "You're paying",
                      style: TextStyle(fontSize: 11, color: OfpayColors.muted),
                    ),
                    const SizedBox(height: 4),
                    Text(
                      widget.amount.formatGhs(),
                      style: const TextStyle(
                        fontSize: 22,
                        fontWeight: FontWeight.bold,
                        color: OfpayColors.fg,
                        letterSpacing: -0.4,
                      ),
                    ),
                    const SizedBox(height: 4),
                    RichText(
                      text: TextSpan(
                        text: 'to ',
                        style: const TextStyle(
                          fontSize: 12,
                          color: OfpayColors.muted,
                        ),
                        children: [
                          TextSpan(
                            text: widget.recipient.recipientName,
                            style: const TextStyle(
                              color: OfpayColors.fg,
                              fontWeight: FontWeight.bold,
                            ),
                          ),
                        ],
                      ),
                    ),
                  ],
                ),
              ),
              const SizedBox(height: 10),

              // Details card
              OfpayCard(
                child: Column(
                  children: [
                    OfpayCardRow(
                      label: 'Receiver device',
                      value: widget.recipient.shortenedId,
                      trailing: Text(
                        widget.recipient.shortenedId,
                        style: const TextStyle(
                          fontFamily: 'monospace',
                          fontSize: 11,
                          fontWeight: FontWeight.bold,
                          color: OfpayColors.fg,
                        ),
                      ),
                    ),
                    const Divider(height: 14),
                    const OfpayCardRow(label: 'Fee', value: 'GH₵ 0.00'),
                    const Divider(height: 14),
                    OfpayCardRow(
                      label: 'Left to spend offline',
                      value: remainingAfterPayment.formatGhs(),
                    ),
                  ],
                ),
              ),
              const SizedBox(height: 12),

              const OfpayAlert(
                title: 'Signed on this phone',
                body:
                    'This payment is signed with your device key on this phone. Your key is not sent to OFPAY or shared in the QR.',
                icon: Icon(Icons.lock_outline),
              ),

              if (_authError != null) ...[
                const SizedBox(height: 10),
                OfpayAlert(
                  title: _authError!,
                  variant: OfpayAlertVariant.bad,
                  icon: const Icon(Icons.error_outline),
                ),
              ],

              const SizedBox(height: 8),
              const Spacer(),
              OfpayButton(
                text: 'Confirm and sign',
                icon: const Icon(Icons.lock_outline, size: 16),
                isLoading: _isSigning,
                onPressed: _handleConfirm,
              ),
              const SizedBox(height: 8),
              OfpayButton(
                text: 'Back',
                variant: OfpayButtonVariant.ghost,
                onPressed: widget.onBack,
              ),
            ],
          ),
        ),
      ),
    );
  }
}
