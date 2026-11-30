import 'package:flutter/material.dart';
import '../core/currency.dart';
import '../core/theme.dart';
import '../models/qr_payload.dart';
import '../state/wallet_state.dart';
import '../widgets/ofpay_alert.dart';
import '../widgets/ofpay_button.dart';
import '../widgets/ofpay_card.dart';

class PayScreen extends StatefulWidget {
  final WalletState walletState;
  final void Function(Pesewas amount, RecipientQrPayload recipient) onContinue;
  final VoidCallback onCancel;

  const PayScreen({
    super.key,
    required this.walletState,
    required this.onContinue,
    required this.onCancel,
  });

  @override
  State<PayScreen> createState() => _PayScreenState();
}

class _PayScreenState extends State<PayScreen> {
  final TextEditingController _amountController =
      TextEditingController(text: '25.00');

  RecipientQrPayload? _scannedRecipient;
  String? _errorMessage;

  @override
  void initState() {
    super.initState();
    // Default simulated scanned recipient as shown in LaTeX spec
    _scannedRecipient = const RecipientQrPayload(
      walletId: 'w_ama_c91e',
      deviceId: 'ama_7f3ac91e4b82',
      recipientName: 'Ama Asante',
    );
  }

  Pesewas get _enteredAmount => Pesewas.parse(_amountController.text);

  void _validateAndContinue() {
    setState(() => _errorMessage = null);

    final allowance = widget.walletState.allowance;
    if (allowance.isExpired) {
      setState(() {
        _errorMessage =
            "Your offline allowance has expired. Request a new one when you're online.";
      });
      return;
    }

    final amount = _enteredAmount;
    if (amount <= Pesewas.zero) {
      setState(() {
        _errorMessage = "Please enter an amount greater than zero.";
      });
      return;
    }

    if (amount > allowance.availableAmount) {
      setState(() {
        _errorMessage =
            "That is more than your ${allowance.availableAmount.formatGhs()} offline allowance.";
      });
      return;
    }

    if (_scannedRecipient == null) {
      setState(() {
        _errorMessage = "Please scan the receiver's QR code first.";
      });
      return;
    }

    widget.onContinue(amount, _scannedRecipient!);
  }

  @override
  Widget build(BuildContext context) {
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
                'Pay',
                style: TextStyle(
                  fontSize: 15,
                  fontWeight: FontWeight.bold,
                  color: OfpayColors.fg,
                ),
              ),
              const SizedBox(height: 12),

              // Amount Field
              const Text(
                'Amount',
                style: TextStyle(
                  fontSize: 11,
                  color: OfpayColors.muted,
                ),
              ),
              const SizedBox(height: 4),
              Container(
                padding:
                    const EdgeInsets.symmetric(horizontal: 12, vertical: 6),
                decoration: BoxDecoration(
                  color: OfpayColors.white,
                  borderRadius: BorderRadius.circular(OfpayRadius.small),
                  border: Border.all(color: OfpayColors.border, width: 0.8),
                ),
                child: Row(
                  children: [
                    const Text(
                      'GH₵ ',
                      style: TextStyle(
                        fontSize: 18,
                        fontWeight: FontWeight.bold,
                        color: OfpayColors.fg,
                      ),
                    ),
                    Expanded(
                      child: TextField(
                        controller: _amountController,
                        keyboardType: const TextInputType.numberWithOptions(
                            decimal: true),
                        onChanged: (_) => setState(() => _errorMessage = null),
                        style: const TextStyle(
                          fontSize: 18,
                          fontWeight: FontWeight.bold,
                          color: OfpayColors.fg,
                        ),
                        decoration: const InputDecoration(
                          border: InputBorder.none,
                          isDense: true,
                        ),
                      ),
                    ),
                  ],
                ),
              ),
              const SizedBox(height: 12),

              // Scanner / Scanned Recipient Card
              InkWell(
                onTap: () {
                  // Simulate toggling or scanning
                  setState(() {
                    _scannedRecipient = const RecipientQrPayload(
                      walletId: 'w_ama_c91e',
                      deviceId: 'ama_7f3ac91e4b82',
                      recipientName: 'Ama Asante',
                    );
                    _errorMessage = null;
                  });
                },
                borderRadius: BorderRadius.circular(OfpayRadius.card),
                child: OfpayCard(
                  padding:
                      const EdgeInsets.symmetric(vertical: 24, horizontal: 16),
                  child: Column(
                    children: [
                      const Icon(
                        Icons.qr_code_scanner,
                        size: 32,
                        color: OfpayColors.fg,
                      ),
                      const SizedBox(height: 8),
                      Text(
                        _scannedRecipient != null
                            ? 'Recipient: ${_scannedRecipient!.recipientName}'
                            : "Scan the receiver's QR code",
                        style: const TextStyle(
                          fontSize: 12.5,
                          fontWeight: FontWeight.bold,
                          color: OfpayColors.fg,
                        ),
                      ),
                      const SizedBox(height: 3),
                      Text(
                        _scannedRecipient != null
                            ? _scannedRecipient!.shortenedId
                            : 'Point your camera at the code on their phone.',
                        style: TextStyle(
                          fontFamily:
                              _scannedRecipient != null ? 'monospace' : null,
                          fontSize: 10,
                          color: OfpayColors.muted,
                        ),
                      ),
                    ],
                  ),
                ),
              ),
              const SizedBox(height: 12),

              if (!widget.walletState.isOnline)
                const OfpayAlert(
                  title: "You're offline",
                  body: 'You can still send this payment.',
                  icon: Icon(Icons.info_outline),
                ),

              if (_errorMessage != null) ...[
                const SizedBox(height: 10),
                OfpayAlert(
                  title: _errorMessage!,
                  variant: OfpayAlertVariant.bad,
                  icon: const Icon(Icons.error_outline),
                ),
              ],

              const Spacer(),
              OfpayButton(
                text: 'Continue',
                onPressed:
                    (_scannedRecipient != null && _enteredAmount > Pesewas.zero)
                        ? _validateAndContinue
                        : null,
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
