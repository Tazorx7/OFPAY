import 'package:flutter/material.dart';
import '../core/currency.dart';
import '../core/theme.dart';
import '../state/wallet_state.dart';
import '../widgets/ofpay_alert.dart';
import '../widgets/ofpay_button.dart';
import '../widgets/ofpay_card.dart';

class RequestAllowanceScreen extends StatefulWidget {
  final WalletState walletState;
  final VoidCallback onAllowanceGranted;
  final VoidCallback onCancel;

  const RequestAllowanceScreen({
    super.key,
    required this.walletState,
    required this.onAllowanceGranted,
    required this.onCancel,
  });

  @override
  State<RequestAllowanceScreen> createState() => _RequestAllowanceScreenState();
}

class _RequestAllowanceScreenState extends State<RequestAllowanceScreen> {
  final TextEditingController _amountController =
      TextEditingController(text: '500.00');
  String? _validationError;

  Pesewas get _requestedPesewas => Pesewas.parse(_amountController.text);

  Future<void> _handleRequest() async {
    setState(() => _validationError = null);

    if (!widget.walletState.isOnline) {
      setState(() {
        _validationError = 'Go online to request an allowance.';
      });
      return;
    }

    final amount = _requestedPesewas;
    if (amount <= Pesewas.zero) {
      setState(() {
        _validationError = 'Please enter a valid amount.';
      });
      return;
    }

    if (amount > widget.walletState.walletBalance) {
      setState(() {
        _validationError = 'That is more than your wallet balance.';
      });
      return;
    }

    try {
      await widget.walletState.requestAllowance(amount.amount);
      widget.onAllowanceGranted();
    } catch (e) {
      setState(() {
        _validationError = e.toString();
      });
    }
  }

  @override
  Widget build(BuildContext context) {
    final requested = _requestedPesewas;
    final isOffline = !widget.walletState.isOnline;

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
          padding: const EdgeInsets.symmetric(horizontal: 20, vertical: 12),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              const Text(
                'Request allowance',
                style: TextStyle(
                  fontSize: 15,
                  fontWeight: FontWeight.bold,
                  color: OfpayColors.fg,
                ),
              ),
              const SizedBox(height: 2),
              const Text(
                'Reserve part of your balance to spend offline.',
                style: TextStyle(
                  fontSize: 11,
                  color: OfpayColors.muted,
                ),
              ),
              const SizedBox(height: 16),

              // Amount input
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
                        fontSize: 16,
                        fontWeight: FontWeight.bold,
                        color: OfpayColors.fg,
                      ),
                    ),
                    Expanded(
                      child: TextField(
                        controller: _amountController,
                        keyboardType: const TextInputType.numberWithOptions(
                            decimal: true),
                        onChanged: (_) =>
                            setState(() => _validationError = null),
                        style: const TextStyle(
                          fontSize: 16,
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

              // Summary card
              OfpayCard(
                child: Column(
                  children: [
                    OfpayCardRow(
                      label: 'Wallet balance',
                      value: widget.walletState.walletBalance.formatGhs(),
                    ),
                    const Divider(height: 14),
                    OfpayCardRow(
                      label: 'Reserved for offline',
                      value: requested.formatGhs(),
                    ),
                    const Divider(height: 14),
                    const OfpayCardRow(
                      label: 'Valid until',
                      value: 'Set by OFPAY',
                    ),
                  ],
                ),
              ),
              const SizedBox(height: 12),

              const OfpayAlert(
                title: 'Offline spending has an expiry',
                body: "You can't spend the allowance offline after it expires.",
                icon: Icon(Icons.info_outline),
              ),

              if (isOffline) ...[
                const SizedBox(height: 10),
                const OfpayAlert(
                  title: "Go online to request an allowance.",
                  variant: OfpayAlertVariant.bad,
                  icon: Icon(Icons.wifi_off),
                ),
              ] else if (_validationError != null) ...[
                const SizedBox(height: 10),
                OfpayAlert(
                  title: _validationError!,
                  variant: OfpayAlertVariant.bad,
                  icon: const Icon(Icons.error_outline),
                ),
              ],

              const Spacer(),
              OfpayButton(
                text: 'Request allowance',
                onPressed: isOffline ? null : () => _handleRequest(),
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
