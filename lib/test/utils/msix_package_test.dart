import 'dart:io';

import 'package:flutter_test/flutter_test.dart';

import '../../utils/msix_package.dart';

void main() {
  test('a non-Windows process never carries package identity', () {
    if (!Platform.isWindows) {
      expect(isMsixPackage(), isFalse);
    }
  });

  test('only APPMODEL_ERROR_NO_PACKAGE means unpackaged', () {
    // APPMODEL_ERROR_NO_PACKAGE: no package identity.
    expect(msixQueryIndicatesPackage(15700), isFalse);
    // ERROR_SUCCESS: the (empty) name buffer was enough.
    expect(msixQueryIndicatesPackage(0), isTrue);
    // ERROR_INSUFFICIENT_BUFFER: packaged, the name just did not fit.
    expect(msixQueryIndicatesPackage(122), isTrue);
    // Any other result also means the query found a package context.
    expect(msixQueryIndicatesPackage(87), isTrue);
  });
}
