import 'package:material_ui/material_ui.dart';
import 'package:qr_flutter/qr_flutter.dart';
import 'main.dart';

class ReceiveScreen extends StatelessWidget {
  const ReceiveScreen({super.key});

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      appBar: AppBar(
        title: const Text("Receive",
            style: TextStyle(fontSize: 18, fontWeight: FontWeight.bold)),
        backgroundColor: Colors.transparent,
        elevation: 0,
        iconTheme: const IconThemeData(color: AppColors.fg),
      ),
      body: Padding(
        padding: const EdgeInsets.all(16.0),
        child: Column(
          children: [
            const Text("Ask the sender to scan this code.",
                style: TextStyle(color: AppColors.muted)),
            const SizedBox(height: 24),
            Container(
              padding: const EdgeInsets.all(24),
              decoration: BoxDecoration(
                color: Colors.white,
                border: Border.all(color: AppColors.border),
                borderRadius: BorderRadius.circular(12),
              ),
              child: Column(
                children: [
                  QrImageView(
                    data: 'ama_7f3a_c91e',
                    version: QrVersions.auto,
                    size: 200.0,
                    foregroundColor: AppColors.fg,
                  ),
                  const SizedBox(height: 16),
                  const Text("Ama Asante",
                      style:
                          TextStyle(fontWeight: FontWeight.bold, fontSize: 16)),
                  const Text("ama_7f3a…c91e",
                      style: TextStyle(
                          color: AppColors.muted,
                          fontSize: 12,
                          fontFamily: 'monospace')),
                ],
              ),
            ),
            const Spacer(),
            const Text("After the sender confirms, scan their payment code.",
                style: TextStyle(color: AppColors.muted, fontSize: 12)),
            const SizedBox(height: 16),
            SizedBox(
              width: double.infinity,
              child: ElevatedButton(
                onPressed: () {},
                style: ElevatedButton.styleFrom(
                    backgroundColor: AppColors.fg,
                    foregroundColor: Colors.white,
                    padding: const EdgeInsets.symmetric(vertical: 16)),
                child: const Text("Scan payment code"),
              ),
            ),
          ],
        ),
      ),
    );
  }
}

// changes by payo
void main() {
  runApp(const MaterialApp(
    debugShowCheckedModeBanner: false,
    home: ReceiveScreen(),
  ));
}
