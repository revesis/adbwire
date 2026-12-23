import 'dart:convert';
import 'dart:io';

import 'package:material_ui/material_ui.dart';
import 'package:mobile_scanner/mobile_scanner.dart';

import 'discovery.g.dart';

const _linkPrefix = 'adbwire://enroll?d=';
const _payloadPrefix = 'adbwire-enroll:v1:';

/// Decode a compact enrollment QR payload into the bootstrap JSON text.
String? decodeEnrollmentPayload(String raw) {
  final text = raw.trim();
  String? encoded;
  if (text.startsWith(_linkPrefix)) {
    final uri = Uri.tryParse(text);
    if (uri == null || uri.scheme != 'adbwire' || uri.host != 'enroll') {
      return null;
    }
    encoded = uri.queryParameters['d'];
  } else if (text.startsWith(_payloadPrefix)) {
    encoded = text.substring(_payloadPrefix.length);
  }
  if (encoded == null || encoded.isEmpty || encoded.length > 2048) {
    return null;
  }
  try {
    final compressed = base64Url.decode(base64Url.normalize(encoded));
    if (compressed.isEmpty || compressed.length > 1600) return null;
    final inflated = gzip.decode(compressed);
    if (inflated.isEmpty || inflated.length > 64 * 1024) return null;
    final decoded = utf8.decode(inflated);
    if (jsonDecode(decoded) is! Map) return null;
    return decoded;
  } catch (_) {
    return null;
  }
}

/// Decode and submit an enrollment QR payload without accepting arbitrary hosts.
Future<bool> enrollQrPayload(DiscoveryApi api, String raw) async {
  final bootstrap = decodeEnrollmentPayload(raw);
  if (bootstrap == null) return false;
  try {
    return await api.enrollBootstrapText(bootstrap);
  } catch (_) {
    return false;
  }
}

class EnrollmentScannerPage extends StatefulWidget {
  const EnrollmentScannerPage({super.key, required this.api});
  final DiscoveryApi api;

  @override
  State<EnrollmentScannerPage> createState() => _EnrollmentScannerPageState();
}

class _EnrollmentScannerPageState extends State<EnrollmentScannerPage> {
  final _controller = MobileScannerController(
    detectionSpeed: DetectionSpeed.noDuplicates,
    formats: [BarcodeFormat.qrCode],
  );
  bool _handled = false;
  bool _busy = false;
  String? _message;

  @override
  void dispose() {
    _controller.dispose();
    super.dispose();
  }

  Future<void> _onDetect(BarcodeCapture capture) async {
    if (_handled) return;
    String? raw;
    for (final barcode in capture.barcodes) {
      final value = barcode.rawValue;
      if (value != null && value.isNotEmpty) {
        raw = value;
        break;
      }
    }
    if (raw == null) return;
    _handled = true;
    if (mounted) setState(() => _busy = true);
    final ok = await enrollQrPayload(widget.api, raw);
    if (!mounted) return;
    if (ok) {
      Navigator.of(context).pop(true);
      return;
    }
    setState(() {
      _busy = false;
      _handled = false;
      _message = 'Enrollment QR is invalid or expired.';
    });
  }

  @override
  Widget build(BuildContext context) => Scaffold(
    appBar: AppBar(title: const Text('Scan enrollment QR')),
    body: Stack(
      fit: StackFit.expand,
      children: [
        MobileScanner(controller: _controller, onDetect: _onDetect),
        if (_busy)
          const ColoredBox(
            color: Color(0x99000000),
            child: Center(child: CircularProgressIndicator()),
          ),
        if (_message != null)
          Positioned(
            left: 20,
            right: 20,
            bottom: 32,
            child: Material(
              color: Theme.of(context).colorScheme.errorContainer,
              borderRadius: BorderRadius.circular(16),
              child: Padding(
                padding: const EdgeInsets.all(16),
                child: Text(
                  _message!,
                  textAlign: TextAlign.center,
                  style: TextStyle(
                    color: Theme.of(context).colorScheme.onErrorContainer,
                  ),
                ),
              ),
            ),
          ),
        Positioned(
          left: 20,
          right: 20,
          top: 20,
          child: Material(
            color: const Color(0xcc000000),
            borderRadius: BorderRadius.circular(16),
            child: const Padding(
              padding: EdgeInsets.all(14),
              child: Text(
                'Scan the adbwire enrollment QR shown by the host command.',
                textAlign: TextAlign.center,
                style: TextStyle(color: Colors.white),
              ),
            ),
          ),
        ),
      ],
    ),
  );
}
