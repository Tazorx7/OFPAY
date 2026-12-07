import 'package:flutter/material.dart';
import 'package:qr_flutter/qr_flutter.dart';
import '../core/theme.dart';
import '../models/qr_payload.dart';
import '../state/wallet_state.dart';
import '../widgets/ofpay_button.dart';
import '../widgets/ofpay_card.dart';

class PaymentReadyScreen extends StatelessWidget {
  final WalletState walletState;
  final PaymentQrPayload payload;
  final String recipientName;
  final VoidCallback onDone;

  const PaymentReadyScreen({
    super.key,
    required this.walletState,
    required this.payload,
    required this.recipientName,
    required this.onDone,
  });

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      backgroundColor: OfpayColors.bgPage,
      appBar: AppBar(
        backgroundColor: OfpayColors.bgPage,
        elevation: 0,
        automaticallyImplyLeading: false,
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
              walletState.isOnline ? 'Online' : 'No network',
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
                'Payment ready',
                style: TextStyle(
                  fontSize: 15,
                  fontWeight: FontWeight.bold,
                  color: OfpayColors.fg,
                ),
              ),
              const SizedBox(height: 2),
              Text(
                'Ask $recipientName to scan this code to receive ${payload.amount.formatGhs()}.',
                style: const TextStyle(
                  fontSize: 11,
                  color: OfpayColors.muted,
                ),
              ),
              const SizedBox(height: 16),

              // Signed QR code Card
              OfpayCard(
                padding:
                    const EdgeInsets.symmetric(vertical: 20, horizontal: 16),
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
                    const SizedBox(height: 10),
                    Text(
                      "Only $recipientName's phone can accept this payment.",
                      style: const TextStyle(
                        fontSize: 10.5,
                        color: OfpayColors.muted,
                      ),
                      textAlign: TextAlign.center,
                    ),
                  ],
                ),
              ),
              const SizedBox(height: 10),

              // Receipt details card
              OfpayCard(
                child: Column(
                  children: [
                    OfpayCardRow(
                      label: 'Receipt',
                      value: payload.shortenedReceipt,
                      trailing: Text(
                        payload.shortenedReceipt,
                        style: const TextStyle(
                          fontFamily: 'monospace',
                          fontSize: 11,
                          fontWeight: FontWeight.bold,
                          color: OfpayColors.fg,
                        ),
                      ),
                    ),
                    const Divider(height: 14),
                    OfpayCardRow(
                      label: 'Time',
                      value:
                          '${payload.timestamp.hour}:${payload.timestamp.minute.toString().padLeft(2, '0')}, ${payload.timestamp.day} ${_monthName(payload.timestamp.month)}',
                    ),
                  ],
                ),
              ),

              const Spacer(),
              OfpayButton(
                text: 'Done',
                onPressed: onDone,
              ),
              const SizedBox(height: 8),
            ],
          ),
        ),
      ),
    );
  }

  String _monthName(int month) {
    const months = [
      'Jan',
      'Feb',
      'Mar',
      'Apr',
      'May',
      'Jun',
      'Jul',
      'Aug',
      'Sep',
      'Oct',
      'Nov',
      'Dec'
    ];
    return months[month - 1];
  }
}
