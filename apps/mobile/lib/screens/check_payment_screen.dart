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
  bool? _isValid;
  bool _isLoading = true;
  bool _isAccepting = false;
  String? _error;

  @override
  void initState() {
    super.initState();
    _loadVerification();
  }

  Future<void> _loadVerification() async {
    try {
      final valid = await widget.walletState.verifyIncomingPayment(
        widget.payload.encode(),
      );
      if (mounted) {
        setState(() {
          _isValid = valid;
          _isLoading = false;
          if (!valid) {
            _error = widget.walletState.error;
          }
        });
      }
    } catch (e) {
      if (mounted) {
        setState(() {
          _error = e.toString();
          _isLoading = false;
        });
      }
    }
  }

  Future<void> _handleAccept() async {
    if (_isValid != true || _isAccepting) return;
    setState(() {
      _isAccepting = true;
      _error = null;
    });
    final accepted = await widget.walletState.acceptIncomingPayment(
      widget.payload.encode(),
      widget.payload,
    );
    if (!mounted) return;
    if (!accepted) {
      setState(() {
        _isAccepting = false;
        _error = widget.walletState.error ?? 'Could not accept this payment';
      });
      return;
    }
    setState(() => _isAccepting = false);
    widget.onAccepted();
  }

  @override
  Widget build(BuildContext context) {
    final allPassed = _isValid == true;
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
                style: const TextStyle(fontSize: 11, color: OfpayColors.muted),
              ),
              const SizedBox(height: 14),

              // Loading state
              if (_isLoading) const Center(child: CircularProgressIndicator()),

              // Error state
              if (_error != null && !_isLoading) ...[
                OfpayAlert(
                  title: 'Verification failed',
                  body: _error!,
                  variant: OfpayAlertVariant.bad,
                  icon: const Icon(Icons.cancel_outlined),
                ),
                const SizedBox(height: 12),
              ],

              // Result (only when loaded and no error)
              if (!_isLoading && _error == null) ...[
                // Alert based on checks
                if (allPassed)
                  const OfpayAlert(
                    title: 'Checked on this phone. Safe to accept.',
                    variant: OfpayAlertVariant.ok,
                    icon: Icon(Icons.lock_outline),
                  )
                else
                  const OfpayAlert(
                    title: "Don't accept this payment",
                    body: 'One or more security checks failed.',
                    variant: OfpayAlertVariant.bad,
                    icon: Icon(Icons.cancel_outlined),
                  ),
                const SizedBox(height: 12),

                // 4 Checks Card - simplified since API only returns valid/invalid
                OfpayCard(
                  child: Column(
                    children: [
                      _buildCheckRow(
                        passed: allPassed,
                        label: 'All security checks passed',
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
                    isLoading: _isAccepting,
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
