import 'package:flutter/material.dart';
import 'package:google_fonts/google_fonts.dart';

import 'pay_screen.dart';
import 'recieve_screen.dart';
import 'check_payment_screen.dart'; // <--- THIS IS IMPORTANT

void main() {
  runApp(const OfpayApp());
}

class AppColors {
  static const bgPage = Color(0xFFFAFAFA);
  static const fg = Color(0xFF171717);
  static const muted = Color(0xFF737373);
  static const mutedBg = Color(0xFFF5F5F5);
  static const border = Color(0xFFE5E5E5);
  static const greenFg = Color(0xFF166534);
  static const greenBg = Color(0xFFF0FDF4);
  static const amberFg = Color(0xFF92400E);
  static const amberBg = Color(0xFFFFFBEB);
}

class OfpayApp extends StatelessWidget {
  const OfpayApp({super.key});

  @override
  Widget build(BuildContext context) {
    return MaterialApp(
      title: 'OFPAY',
      debugShowCheckedModeBanner: false,
      theme: ThemeData(
        scaffoldBackgroundColor: AppColors.bgPage,
        colorScheme: ColorScheme.fromSeed(seedColor: AppColors.fg),
        textTheme: GoogleFonts.interTextTheme(Theme.of(context).textTheme)
            .apply(bodyColor: AppColors.fg, displayColor: AppColors.fg),
      ),
      home: const WalletScreen(),
    );
  }
}

class WalletScreen extends StatelessWidget {
  const WalletScreen({super.key});

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      body: SafeArea(
        child: Padding(
          padding: const EdgeInsets.all(16.0),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              // HEADER ROW WITH TEST BUTTON
              Row(
                mainAxisAlignment: MainAxisAlignment.spaceBetween,
                children: [
                  const Text(
                    "Wallet",
                    style: TextStyle(color: AppColors.muted),
                  ),
                  GestureDetector(
                    onTap: () {
                      Navigator.push(
                        context,
                        MaterialPageRoute(
                          builder: (context) => const CheckPaymentScreen(),
                        ),
                      );
                    },
                    child: const Text(
                      "(Test Receiver)",
                      style: TextStyle(
                        color: Colors.blue,
                        fontSize: 12,
                        fontWeight: FontWeight.bold,
                      ),
                    ),
                  ),
                ],
              ),
              const SizedBox(height: 8),
              const Text(
                "Kwame Mensah",
                style: TextStyle(fontWeight: FontWeight.bold, fontSize: 16),
              ),
              const SizedBox(height: 16),

              // Wallet Balance Card
              Container(
                width: double.infinity,
                padding: const EdgeInsets.all(16),
                decoration: BoxDecoration(
                  color: Colors.white,
                  border: Border.all(color: AppColors.border),
                  borderRadius: BorderRadius.circular(12),
                ),
                child: const Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text(
                      "Wallet balance",
                      style: TextStyle(color: AppColors.muted, fontSize: 12),
                    ),
                    SizedBox(height: 4),
                    Text(
                      "GH₵ 1,280.50",
                      style: TextStyle(
                        fontWeight: FontWeight.bold,
                        fontSize: 24,
                      ),
                    ),
                  ],
                ),
              ),
              const SizedBox(height: 12),

              // Offline Allowance Card
              Container(
                width: double.infinity,
                padding: const EdgeInsets.all(16),
                decoration: BoxDecoration(
                  color: Colors.white,
                  border: Border.all(color: AppColors.border),
                  borderRadius: BorderRadius.circular(12),
                ),
                child: const Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text(
                      "Available to spend offline",
                      style: TextStyle(color: AppColors.muted, fontSize: 12),
                    ),
                    SizedBox(height: 4),
                    Text(
                      "GH₵ 320.00",
                      style: TextStyle(
                        fontWeight: FontWeight.bold,
                        fontSize: 18,
                      ),
                    ),
                    SizedBox(height: 8),
                    LinearProgressIndicator(
                      value: 0.64,
                      backgroundColor: AppColors.border,
                      color: AppColors.fg,
                      minHeight: 4,
                    ),
                    SizedBox(height: 4),
                    Text(
                      "Of GH₵ 500.00. Expires 5 Dec, 18:00.",
                      style: TextStyle(color: AppColors.muted, fontSize: 10),
                    ),
                  ],
                ),
              ),
              const SizedBox(height: 16),

              // Buttons
              Row(
                children: [
                  Expanded(
                    child: OutlinedButton(
                      onPressed: () {
                        Navigator.push(
                          context,
                          MaterialPageRoute(
                            builder: (context) => const ReceiveScreen(),
                          ),
                        );
                      },
                      style: OutlinedButton.styleFrom(
                        side: const BorderSide(color: AppColors.border),
                        foregroundColor: AppColors.fg,
                        padding: const EdgeInsets.symmetric(vertical: 16),
                      ),
                      child: const Text("↙ Receive"),
                    ),
                  ),
                  const SizedBox(width: 12),
                  Expanded(
                    child: ElevatedButton(
                      onPressed: () {
                        Navigator.push(
                          context,
                          MaterialPageRoute(
                            builder: (context) => const PayScreen(),
                          ),
                        );
                      },
                      style: ElevatedButton.styleFrom(
                        backgroundColor: AppColors.fg,
                        foregroundColor: Colors.white,
                        padding: const EdgeInsets.symmetric(vertical: 16),
                      ),
                      child: const Text("↗ Pay"),
                    ),
                  ),
                ],
              ),
              const SizedBox(height: 24),

              // Recent Activity
              const Text(
                "Recent activity",
                style: TextStyle(fontWeight: FontWeight.bold),
              ),
              const SizedBox(height: 12),

              // Mock Data Row
              Row(
                children: [
                  const CircleAvatar(
                    backgroundColor: AppColors.mutedBg,
                    radius: 16,
                    child: Text("AA", style: TextStyle(fontSize: 10)),
                  ),
                  const SizedBox(width: 12),
                  const Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Text(
                        "Ama Asante",
                        style: TextStyle(
                          fontWeight: FontWeight.bold,
                          fontSize: 14,
                        ),
                      ),
                      Text(
                        "Today, 8:52",
                        style: TextStyle(color: AppColors.muted, fontSize: 12),
                      ),
                    ],
                  ),
                  const Spacer(),
                  Column(
                    crossAxisAlignment: CrossAxisAlignment.end,
                    children: [
                      const Text(
                        "-GH₵ 25.00",
                        style: TextStyle(
                          fontWeight: FontWeight.bold,
                          fontSize: 14,
                        ),
                      ),
                      const SizedBox(height: 4),
                      Container(
                        padding: const EdgeInsets.symmetric(
                          horizontal: 6,
                          vertical: 2,
                        ),
                        decoration: BoxDecoration(
                          color: AppColors.amberBg,
                          borderRadius: BorderRadius.circular(4),
                        ),
                        child: const Text(
                          "Pending",
                          style: TextStyle(
                            fontSize: 10,
                            color: AppColors.amberFg,
                          ),
                        ),
                      ),
                    ],
                  ),
                ],
              ),
            ],
          ),
        ),
      ),
    );
  }
}
