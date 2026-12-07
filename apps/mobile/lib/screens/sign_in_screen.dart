import 'package:flutter/material.dart';
import '../core/theme.dart';
import '../state/wallet_state.dart';
import '../widgets/ofpay_alert.dart';
import '../widgets/ofpay_button.dart';

class SignInScreen extends StatefulWidget {
  final WalletState walletState;
  final VoidCallback onSignedIn;

  const SignInScreen({
    super.key,
    required this.walletState,
    required this.onSignedIn,
  });

  @override
  State<SignInScreen> createState() => _SignInScreenState();
}

class _SignInScreenState extends State<SignInScreen> {
  final TextEditingController _emailController =
      TextEditingController(text: 'kwame@example.com');
  final TextEditingController _passwordController =
      TextEditingController(text: '••••••••');
  String? _errorMessage;

  Future<void> _handleSignIn() async {
    setState(() => _errorMessage = null);

    if (!widget.walletState.isOnline) {
      setState(() {
        _errorMessage =
            'You need a connection to sign in. After that, your wallet works offline.';
      });
      return;
    }

    if (_emailController.text.trim().isEmpty ||
        _passwordController.text.trim().isEmpty) {
      setState(() {
        _errorMessage = 'Email or password is incorrect.';
      });
      return;
    }

    try {
      await widget.walletState.login(
        phoneE164: _emailController.text.trim(),
        password: _passwordController.text.trim(),
      );
      widget.onSignedIn();
    } catch (e) {
      setState(() {
        _errorMessage = 'Email or password is incorrect.';
      });
    }
  }

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      backgroundColor: OfpayColors.bgPage,
      appBar: AppBar(
        backgroundColor: OfpayColors.bgPage,
        elevation: 0,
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
          padding: const EdgeInsets.symmetric(horizontal: 24, vertical: 16),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              const SizedBox(height: 12),
              const Text(
                'OFPAY',
                style: TextStyle(
                  fontSize: 26,
                  fontWeight: FontWeight.bold,
                  color: OfpayColors.fg,
                  letterSpacing: -0.5,
                ),
              ),
              const SizedBox(height: 4),
              const Text(
                'Pay anywhere. Reconcile everywhere.',
                style: TextStyle(
                  fontSize: 13,
                  color: OfpayColors.muted,
                ),
              ),
              const SizedBox(height: 32),
              const Text(
                'Sign in to your wallet',
                style: TextStyle(
                  fontSize: 15,
                  fontWeight: FontWeight.w600,
                  color: OfpayColors.fg,
                ),
              ),
              const SizedBox(height: 16),
              _buildField(
                label: 'Email',
                controller: _emailController,
                keyboardType: TextInputType.emailAddress,
              ),
              const SizedBox(height: 12),
              _buildField(
                label: 'Password',
                controller: _passwordController,
                obscureText: true,
              ),
              const SizedBox(height: 8),
              const Text(
                'You need a connection to sign in. After that, your wallet works offline.',
                style: TextStyle(
                  fontSize: 11,
                  color: OfpayColors.muted,
                  height: 1.3,
                ),
              ),
              if (_errorMessage != null) ...[
                const SizedBox(height: 14),
                OfpayAlert(
                  title: _errorMessage!,
                  variant: OfpayAlertVariant.bad,
                  icon: const Icon(Icons.error_outline),
                ),
              ],
              const Spacer(),
              OfpayButton(
                text: 'Sign in',
                onPressed: () => _handleSignIn(),
              ),
              const SizedBox(height: 8),
              OfpayButton(
                text: 'Create an account',
                variant: OfpayButtonVariant.outline,
                onPressed: () {
                  ScaffoldMessenger.of(context).showSnackBar(
                    const SnackBar(
                      content: Text(
                        'Registering creates the device key and registers its public key.',
                      ),
                    ),
                  );
                },
              ),
              const SizedBox(height: 16),
              // Helper to toggle connection for demo purposes
              Center(
                child: TextButton.icon(
                  onPressed: () {
                    widget.walletState.toggleNetwork();
                    setState(() => _errorMessage = null);
                  },
                  icon: Icon(
                    widget.walletState.isOnline ? Icons.wifi : Icons.wifi_off,
                    size: 14,
                    color: OfpayColors.muted,
                  ),
                  label: Text(
                    widget.walletState.isOnline
                        ? 'Simulate Disconnect'
                        : 'Simulate Connect',
                    style: const TextStyle(
                      fontSize: 11,
                      color: OfpayColors.muted,
                    ),
                  ),
                ),
              ),
            ],
          ),
        ),
      ),
    );
  }

  Widget _buildField({
    required String label,
    required TextEditingController controller,
    bool obscureText = false,
    TextInputType? keyboardType,
  }) {
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Text(
          label,
          style: const TextStyle(
            fontSize: 11,
            color: OfpayColors.muted,
          ),
        ),
        const SizedBox(height: 4),
        Container(
          decoration: BoxDecoration(
            color: OfpayColors.white,
            borderRadius: BorderRadius.circular(OfpayRadius.small),
            border: Border.all(color: OfpayColors.border, width: 0.8),
          ),
          child: TextField(
            controller: controller,
            obscureText: obscureText,
            keyboardType: keyboardType,
            style: const TextStyle(
              fontSize: 13,
              color: OfpayColors.fg,
            ),
            decoration: const InputDecoration(
              isDense: true,
              contentPadding:
                  EdgeInsets.symmetric(horizontal: 12, vertical: 10),
              border: InputBorder.none,
            ),
          ),
        ),
      ],
    );
  }
}
