import 'package:material_ui/material_ui.dart';
import 'main.dart';

class CheckPaymentScreen extends StatelessWidget {
  const CheckPaymentScreen({super.key});

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      appBar: AppBar(
        title: const Text("Check payment",
            style: TextStyle(fontSize: 18, fontWeight: FontWeight.bold)),
        backgroundColor: Colors.transparent,
        elevation: 0,
        iconTheme: const IconThemeData(color: AppColors.fg),
      ),
      body: SafeArea(
        child: SingleChildScrollView(
          padding: const EdgeInsets.all(16),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              const Text("GH₵ 25.00 from Kwame Mensah",
                  style: TextStyle(fontWeight: FontWeight.bold, fontSize: 16)),
              const SizedBox(height: 16),
              Container(
                padding: const EdgeInsets.all(16),
                decoration: BoxDecoration(
                  color: AppColors.greenBg,
                  border: Border.all(color: AppColors.greenFg),
                  borderRadius: BorderRadius.circular(12),
                ),
                child: const Row(
                  children: [
                    Icon(Icons.lock, color: AppColors.greenFg),
                    SizedBox(width: 12),
                    Expanded(
                      child: Text(
                        "Checked on this phone. Safe to accept.",
                        style: TextStyle(
                            color: AppColors.greenFg,
                            fontWeight: FontWeight.bold),
                      ),
                    ),
                  ],
                ),
              ),
              const SizedBox(height: 16),
              Container(
                padding: const EdgeInsets.all(16),
                decoration: BoxDecoration(
                  color: Colors.white,
                  border: Border.all(color: AppColors.border),
                  borderRadius: BorderRadius.circular(12),
                ),
                child: Column(
                  children: [
                    _buildCheckRow("Signature is valid"),
                    _buildCheckRow(
                        "Sender's allowance is genuine and has not expired"),
                    _buildCheckRow("Amount is within sender's allowance"),
                    _buildCheckRow("Not seen on this phone before"),
                  ],
                ),
              ),
              const SizedBox(height: 16),
              const Text(
                  "You'll see this payment as Pending until it is confirmed.",
                  style: TextStyle(color: AppColors.muted, fontSize: 12)),
            ],
          ),
        ),
      ),
      bottomNavigationBar: SafeArea(
        child: Padding(
          padding: const EdgeInsets.fromLTRB(16, 8, 16, 8),
          child: Column(
            mainAxisSize: MainAxisSize.min,
            children: [
              SizedBox(
                width: double.infinity,
                child: ElevatedButton(
                  onPressed: () => Navigator.pop(context, true),
                  style: ElevatedButton.styleFrom(
                    backgroundColor: AppColors.fg,
                    foregroundColor: Colors.white,
                    padding: const EdgeInsets.symmetric(vertical: 16),
                  ),
                  child: const Text("Accept GH₵ 25.00"),
                ),
              ),
              const SizedBox(height: 8),
              SizedBox(
                width: double.infinity,
                child: TextButton(
                  onPressed: () => Navigator.pop(context, false),
                  child: const Text("Decline",
                      style: TextStyle(color: AppColors.fg)),
                ),
              ),
            ],
          ),
        ),
      ),
    );
  }

  Widget _buildCheckRow(String text) {
    return Padding(
      padding: const EdgeInsets.symmetric(vertical: 8.0),
      child: Row(
        children: [
          const Icon(Icons.check_circle, color: AppColors.greenFg, size: 20),
          const SizedBox(width: 12),
          Expanded(child: Text(text, style: const TextStyle(fontSize: 14))),
        ],
      ),
    );
  }
}

// pls don't crush my code, I worked hard on it.
void main() {
  runApp(const MaterialApp(
    debugShowCheckedModeBanner: false,
    home: CheckPaymentScreen(),
  ));
}
