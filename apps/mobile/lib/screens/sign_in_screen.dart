import 'package:flutter/material.dart';
import '../core/api_client.dart';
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
  final TextEditingController _phoneController = TextEditingController();
  final TextEditingController _passwordController = TextEditingController();
  final TextEditingController _nameController = TextEditingController();
  bool _isRegistering = false;
  bool _submitting = false;
  String? _errorMessage;

  @override
  void dispose() {
    _phoneController.dispose();
    _passwordController.dispose();
    _nameController.dispose();
    super.dispose();
  }

  String _describeError(Object error) {
    if (error is ApiException) return error.message;
    if (error is NetworkException) return error.message;
    final stateError = widget.walletState.error;
    if (stateError != null && stateError.isNotEmpty) return stateError;
    if (error is StateError) return error.message;
    return 'Could not complete that request. Please try again.';
  }

  Future<void> _handleSubmit() async {
    if (_submitting) return;
    setState(() => _errorMessage = null);

    final phone = _phoneController.text.trim();
    final password = _passwordController.text;

    if (phone.isEmpty || password.isEmpty) {
      setState(() {
        _errorMessage = _isRegistering
            ? 'Enter your phone number and a password.'
            : 'Enter your phone number and password.';
      });
      return;
    }
    if (_isRegistering && password.length < 8) {
      setState(() {
        _errorMessage = 'Password must be at least 8 characters.';
      });
      return;
    }

    setState(() => _submitting = true);
    try {
      if (_isRegistering) {
        final displayName = _nameController.text.trim();
        await widget.walletState.register(
          phoneE164: phone,
          password: password,
          displayName: displayName.isEmpty ? null : displayName,
        );
      } else {
        await widget.walletState.login(
          phoneE164: phone,
          password: password,
        );
      }
      if (!mounted) return;
      widget.onSignedIn();
    } catch (e) {
      if (!mounted) return;
      setState(() {
        _errorMessage = _describeError(e);
      });
    } finally {
      if (mounted) {
        setState(() => _submitting = false);
      }
    }
  }

  void _toggleMode() {
    setState(() {
      _isRegistering = !_isRegistering;
      _errorMessage = null;
    });
  }

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      backgroundColor: OfpayColors.bgPage,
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
              Text(
                _isRegistering
                    ? 'Create your wallet'
                    : 'Sign in to your wallet',
                style: const TextStyle(
                  fontSize: 15,
                  fontWeight: FontWeight.w600,
                  color: OfpayColors.fg,
                ),
              ),
              const SizedBox(height: 16),
              if (_isRegistering) ...[
                _buildField(
                  label: 'Display name (optional)',
                  controller: _nameController,
                  hintText: 'Ama Mensah',
                  keyboardType: TextInputType.name,
                ),
                const SizedBox(height: 12),
              ],
              _buildField(
                label: 'Phone number',
                controller: _phoneController,
                hintText: '+233201234567',
                keyboardType: TextInputType.phone,
              ),
              const SizedBox(height: 12),
              _buildField(
                label: 'Password',
                controller: _passwordController,
                hintText: _isRegistering ? 'At least 8 characters' : null,
                obscureText: true,
              ),
              const SizedBox(height: 8),
              Text(
                _isRegistering
                    ? 'Use an international phone number such as +233201234567. After this, your wallet works offline.'
                    : 'You need a connection to sign in. After that, your wallet works offline.',
                style: const TextStyle(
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
                text: _isRegistering ? 'Create account' : 'Sign in',
                isLoading: _submitting,
                onPressed: () => _handleSubmit(),
              ),
              const SizedBox(height: 8),
              OfpayButton(
                text: _isRegistering ? 'Back to sign in' : 'Create an account',
                variant: OfpayButtonVariant.outline,
                onPressed: _submitting ? null : _toggleMode,
              ),
              const SizedBox(height: 16),
            ],
          ),
        ),
      ),
    );
  }

  Widget _buildField({
    required String label,
    required TextEditingController controller,
    String? hintText,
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
            decoration: InputDecoration(
              isDense: true,
              hintText: hintText,
              hintStyle: const TextStyle(
                fontSize: 13,
                color: OfpayColors.muted,
              ),
              contentPadding:
                  const EdgeInsets.symmetric(horizontal: 12, vertical: 10),
              border: InputBorder.none,
            ),
          ),
        ),
      ],
    );
  }
}
