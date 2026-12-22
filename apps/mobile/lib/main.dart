import 'dart:async';
import 'dart:convert';
import 'dart:typed_data';

import 'package:flutter/material.dart';
import 'package:http/http.dart' as http;

import 'core/api_client.dart';
import 'core/encoding.dart';
import 'core/theme.dart';
import 'engine/pay_engine.dart';
import 'models/qr_payload.dart';
import 'screens/activity_screen.dart';
import 'screens/check_payment_screen.dart';
import 'screens/confirm_payment_screen.dart';
import 'screens/pay_screen.dart';
import 'screens/payment_ready_screen.dart';
import 'screens/receive_screen.dart';
import 'screens/request_allowance_screen.dart';
import 'screens/scanner_screen.dart';
import 'screens/security_screen.dart';
import 'screens/sign_in_screen.dart';
import 'screens/wallet_screen.dart';
import 'services/auth_service.dart';
import 'services/auto_sync_service.dart';
import 'services/device_service.dart';
import 'services/device_signer.dart';
import 'services/database.dart';
import 'services/wallet_service.dart';
import 'state/wallet_state.dart';

import 'package:flutter_secure_storage/flutter_secure_storage.dart';

void main() {
  runApp(const OfpayApp());
}

class OfpayApp extends StatefulWidget {
  const OfpayApp({super.key});

  @override
  State<OfpayApp> createState() => _OfpayAppState();
}

class _OfpayAppState extends State<OfpayApp> with WidgetsBindingObserver {
  late final ApiClient _apiClient;
  late final AuthService _authService;
  late final WalletService _walletService;
  late final DeviceService _deviceService;
  DeviceSigner? _deviceSigner;
  PayEngine? _engine;
  OfpayDatabase? _database;
  late final WalletState _walletState;
  AutoSyncService? _autoSyncService;

  bool _initializing = true;
  bool _isSignedIn = false;
  String? _startupError;

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);
    _initialize();
  }

  Future<void> _initialize() async {
    final ApiClient apiClient;
    try {
      apiClient = ApiClient(client: http.Client());
    } on StateError catch (error) {
      if (mounted) {
        setState(() {
          _startupError = error.message;
          _initializing = false;
        });
      }
      return;
    }
    _apiClient = apiClient;
    _authService = AuthService(client: _apiClient, storage: TokenStorage());
    _walletService = WalletService(client: _apiClient);
    _deviceService = DeviceService(client: _apiClient);

    // Engine and database are optional in test/dev environments
    PayEngine? engine;
    OfpayDatabase? database;
    try {
      engine = PayEngine.open();
      database = await OfpayDatabase.open();
    } catch (_) {
      // Engine/native lib not available (e.g. in tests) — continue without it
    }

    _deviceSigner = engine != null
        ? DeviceSigner(storage: const FlutterSecureStorage())
        : null;
    _engine = engine;
    _database = database;
    _walletState = WalletState(
      authService: _authService,
      walletService: _walletService,
      deviceService: _deviceService,
      deviceSigner: _deviceSigner,
      engine: _engine,
      database: _database,
    );
    // Every API response (success or error) refreshes the trusted clock (A4).
    _apiClient.onServerTime = _walletState.recordServerTime;

    // Auto-sync: retry pending outgoing payments and poll chain status
    // (A8). Only start when the wallet service and database are configured.
    if (_database != null) {
      _autoSyncService = AutoSyncService(
        walletState: _walletState,
        walletService: _walletService,
        database: _database!,
      );
      _autoSyncService!.start();
    }

    try {
      _isSignedIn = await _walletState.restoreSession().timeout(
            const Duration(seconds: 5),
            onTimeout: () => _walletState.isSignedIn,
          );
    } catch (_) {
      // Fall through with whatever was restored locally.
      _isSignedIn = _walletState.isSignedIn;
    }

    if (mounted) {
      setState(() => _initializing = false);
    }
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    super.didChangeAppLifecycleState(state);
    // Refresh on app resume (A8): retry pending syncs and reconcile in-flight
    // payments when the user brings the app back to the foreground.
    if (state == AppLifecycleState.resumed) {
      unawaited(_autoSyncService?.onResume());
    }
  }

  @override
  void dispose() {
    _autoSyncService?.stop();
    WidgetsBinding.instance.removeObserver(this);
    if (_startupError == null) {
      _walletState.dispose();
    }
    _database?.close();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    if (_initializing) {
      return MaterialApp(
        title: 'OFPAY',
        debugShowCheckedModeBanner: false,
        theme: _buildTheme(),
        home: const Scaffold(body: Center(child: CircularProgressIndicator())),
      );
    }

    if (_startupError != null) {
      return MaterialApp(
        title: 'OFPAY',
        debugShowCheckedModeBanner: false,
        theme: _buildTheme(),
        home: Scaffold(
          body: Center(
            child: Padding(
              padding: const EdgeInsets.all(24),
              child: Text(
                'OFPAY is not configured: $_startupError',
                textAlign: TextAlign.center,
              ),
            ),
          ),
        ),
      );
    }

    return MaterialApp(
      title: 'OFPAY',
      debugShowCheckedModeBanner: false,
      theme: _buildTheme(),
      home: _isSignedIn
          ? MainNavigationContainer(walletState: _walletState)
          : SignInScreen(
              walletState: _walletState,
              onSignedIn: () => setState(() => _isSignedIn = true),
            ),
    );
  }

  ThemeData _buildTheme() {
    // Theme is defined in core/theme.dart; imported lazily to avoid
    // circular import issues during initialization.
    return OfpayTheme.lightTheme;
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
            Navigator.of(context).pop();
            _openCheckPayment();
          },
          onCancel: () => Navigator.of(context).pop(),
        ),
      ),
    );
  }

  /// Opens the camera scanner and returns the decoded value, or null on
  /// cancel. [decode] receives the QR's raw bytes, never a string.
  Future<T?> _scan<T>({
    required String title,
    required String hint,
    required ScanDecoder<T> decode,
  }) {
    return Navigator.of(context).push<T>(
      MaterialPageRoute(
        fullscreenDialog: true,
        builder: (_) =>
            ScannerScreen<T>(title: title, hint: hint, decode: decode),
      ),
    );
  }

  void _openPay() {
    Navigator.of(context).push(
      MaterialPageRoute(
        builder: (_) => PayScreen(
          walletState: widget.walletState,
          onScan: () => _scan<RecipientQrPayload>(
            title: 'Scan to pay',
            hint: "Point the camera at the receiver's OFPAY code.",
            decode: (bytes) =>
                widget.walletState.readWalletCard(_qrText(bytes)),
          ),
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

  Future<void> _openCheckPayment() async {
    final payload = await _scan<PaymentQrPayload>(
      title: 'Check payment',
      hint: "Point the camera at the sender's payment code.",
      decode: (bytes) => widget.walletState.readPaymentPayload(_qrText(bytes)),
    );
    if (payload == null || !mounted) return;

    Navigator.of(context).push(
      MaterialPageRoute(
        builder: (_) => CheckPaymentScreen(
          walletState: widget.walletState,
          payload: payload,
          onAccepted: () {
            Navigator.of(context).pop();
            setState(() => _tabIndex = 1);
            ScaffoldMessenger.of(context).showSnackBar(
              const SnackBar(
                content: Text(
                  'Payment saved locally. It confirms after the sender syncs.',
                ),
              ),
            );
          },
          onDeclined: () => Navigator.of(context).pop(),
        ),
      ),
    );
  }

  /// Signed payloads are raw CBOR bytes; legacy demo strings are UTF-8.
  String _qrText(Uint8List bytes) {
    final asText = utf8.decode(bytes, allowMalformed: true);
    return asText.startsWith('OFPAY_') ? asText : bytesToHex(bytes);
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
