import 'package:flutter/material.dart';
import 'core/currency.dart';
import 'core/theme.dart';
import 'models/qr_payload.dart';
import 'screens/activity_screen.dart';
import 'screens/check_payment_screen.dart';
import 'screens/confirm_payment_screen.dart';
import 'screens/pay_screen.dart';
import 'screens/payment_ready_screen.dart';
import 'screens/receive_screen.dart';
import 'screens/request_allowance_screen.dart';
import 'screens/security_screen.dart';
import 'screens/sign_in_screen.dart';
import 'screens/wallet_screen.dart';
import 'state/wallet_state.dart';

void main() {
  runApp(const OfpayApp());
}

class OfpayApp extends StatefulWidget {
  const OfpayApp({super.key});

  @override
  State<OfpayApp> createState() => _OfpayAppState();
}

class _OfpayAppState extends State<OfpayApp> {
  final WalletState _walletState = WalletState();

  @override
  void initState() {
    super.initState();
    _walletState.addListener(() => setState(() {}));
  }

  @override
  void dispose() {
    _walletState.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    return MaterialApp(
      title: 'OFPAY',
      debugShowCheckedModeBanner: false,
      theme: OfpayTheme.lightTheme,
      home: _walletState.isSignedIn
          ? MainNavigationContainer(walletState: _walletState)
          : SignInScreen(
              walletState: _walletState,
              onSignedIn: () => setState(() {}),
            ),
    );
  }
}

class MainNavigationContainer extends StatefulWidget {
  final WalletState walletState;

  const MainNavigationContainer({super.key, required this.walletState});

  @override
  State<MainNavigationContainer> createState() =>
      _MainNavigationContainerState();
}

class _MainNavigationContainerState extends State<MainNavigationContainer> {
  int _tabIndex = 0;

  void _navigateToTab(int index) {
    setState(() => _tabIndex = index);
  }

  void _openRequestAllowance() {
    Navigator.of(context).push(
      MaterialPageRoute(
        builder: (_) => RequestAllowanceScreen(
          walletState: widget.walletState,
          onAllowanceGranted: () {
            Navigator.of(context).pop();
            ScaffoldMessenger.of(context).showSnackBar(
              const SnackBar(content: Text('Offline allowance granted.')),
            );
          },
          onCancel: () => Navigator.of(context).pop(),
        ),
      ),
    );
  }

  void _openReceive() {
    Navigator.of(context).push(
      MaterialPageRoute(
        builder: (_) => ReceiveScreen(
          walletState: widget.walletState,
          onScanPaymentCode: () {
            // When receiver clicks "Scan payment code", simulate reading a signed QR code
            // to show CheckPaymentScreen (Screen 9)
            Navigator.of(context).pop();
            _openCheckPayment();
          },
          onCancel: () => Navigator.of(context).pop(),
        ),
      ),
    );
  }

  void _openPay() {
    Navigator.of(context).push(
      MaterialPageRoute(
        builder: (_) => PayScreen(
          walletState: widget.walletState,
          onContinue: (amount, recipient) {
            Navigator.of(context).push(
              MaterialPageRoute(
                builder: (_) => ConfirmPaymentScreen(
                  walletState: widget.walletState,
                  amount: amount,
                  recipient: recipient,
                  onConfirmed: (payload) {
                    Navigator.of(context).pushReplacement(
                      MaterialPageRoute(
                        builder: (_) => PaymentReadyScreen(
                          walletState: widget.walletState,
                          payload: payload,
                          recipientName: recipient.recipientName,
                          onDone: () {
                            Navigator.of(context)
                                .popUntil((route) => route.isFirst);
                          },
                        ),
                      ),
                    );
                  },
                  onBack: () => Navigator.of(context).pop(),
                  onAbortToWallet: () {
                    Navigator.of(context).popUntil((route) => route.isFirst);
                  },
                ),
              ),
            );
          },
          onCancel: () => Navigator.of(context).pop(),
        ),
      ),
    );
  }

  void _openCheckPayment() {
    // Generate a sample verified incoming payment payload from Kwame Mensah
    final samplePayload = PaymentQrPayload(
      transactionId:
          'tx_${DateTime.now().millisecondsSinceEpoch.toRadixString(16)}',
      senderWallet: 'w_kwame_77a1',
      senderDevice: 'kwame_98b2e04df1a2',
      senderName: 'Kwame Mensah',
      recipientWallet: widget.walletState.walletId,
      amount: const Pesewas(2500), // GH₵ 25.00
      allowanceId: 'allw_sample_912',
      counter: 12,
      timestamp: DateTime.now(),
      signature: 'ed25519_sig_valid_offline_test',
    );

    Navigator.of(context).push(
      MaterialPageRoute(
        builder: (_) => CheckPaymentScreen(
          walletState: widget.walletState,
          payload: samplePayload,
          onAccepted: () {
            Navigator.of(context).pop();
            setState(() => _tabIndex = 1); // switch to Activity to see pending
            ScaffoldMessenger.of(context).showSnackBar(
              const SnackBar(
                content:
                    Text('Payment accepted as Pending local verification.'),
              ),
            );
          },
          onDeclined: () => Navigator.of(context).pop(),
        ),
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    switch (_tabIndex) {
      case 0:
        return WalletScreen(
          walletState: widget.walletState,
          onPay: _openPay,
          onReceive: _openReceive,
          onRequestAllowance: _openRequestAllowance,
          onNavigate: _navigateToTab,
        );
      case 1:
        return ActivityScreen(
          walletState: widget.walletState,
          onNavigate: _navigateToTab,
        );
      case 2:
        return SecurityScreen(
          walletState: widget.walletState,
          onNavigate: _navigateToTab,
        );
      default:
        return WalletScreen(
          walletState: widget.walletState,
          onPay: _openPay,
          onReceive: _openReceive,
          onRequestAllowance: _openRequestAllowance,
          onNavigate: _navigateToTab,
        );
    }
  }
}
