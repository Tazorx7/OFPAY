import 'dart:ffi';

import 'package:ffi/ffi.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:ofpay_mobile/engine/pay_engine.dart';

void main() {
  test('allocateCString NUL-terminates exact-length input', () {
    final ptr = allocateCString('abc');
    try {
      expect(
        ptr.cast<Uint8>().asTypedList(4),
        orderedEquals(<int>[0x61, 0x62, 0x63, 0]),
      );
    } finally {
      malloc.free(ptr);
    }
  });

  test('allocateCString NUL-terminates empty input', () {
    final ptr = allocateCString('');
    try {
      expect(ptr.cast<Uint8>().asTypedList(1), orderedEquals(<int>[0]));
    } finally {
      malloc.free(ptr);
    }
  });

  test('allocateCString terminates multi-byte UTF-8 input', () {
    final ptr = allocateCString('é');
    try {
      expect(
        ptr.cast<Uint8>().asTypedList(3),
        orderedEquals(<int>[0xc3, 0xa9, 0]),
      );
    } finally {
      malloc.free(ptr);
    }
  });
}
