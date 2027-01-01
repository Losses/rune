import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:rune/utils/linux_font.dart';

void main() {
  group('parseFontconfigFamily', () {
    test('returns single family name trimmed', () {
      expect(parseFontconfigFamily('DejaVu Sans'), 'DejaVu Sans');
      expect(parseFontconfigFamily('  Noto Sans\n'), 'Noto Sans');
    });

    test('returns first non-empty family from comma-separated list', () {
      expect(parseFontconfigFamily('DejaVu Sans,Fallback'), 'DejaVu Sans');
      expect(
        parseFontconfigFamily(' ,  Liberation Sans , DejaVu Sans '),
        'Liberation Sans',
      );
    });

    test('returns null for empty, whitespace, or comma-only output', () {
      expect(parseFontconfigFamily(''), isNull);
      expect(parseFontconfigFamily('   \n\t  '), isNull);
      expect(parseFontconfigFamily(', , ,'), isNull);
    });
  });

  group('resolveLinuxDefaultFont', () {
    test('returns null on non-Linux without invoking process', () {
      var called = false;
      final font = resolveLinuxDefaultFont(
        isLinux: false,
        runSync: (_, _) {
          called = true;
          return ProcessResult(0, 0, 'DejaVu Sans', '');
        },
      );
      expect(font, isNull);
      expect(called, isFalse);
    });

    test('parses successful fc-match output', () {
      final font = resolveLinuxDefaultFont(
        isLinux: true,
        runSync: (executable, arguments) {
          expect(executable, 'fc-match');
          expect(arguments, const ['--format=%{family}', 'sans-serif']);
          return ProcessResult(0, 0, 'DejaVu Sans,Fallback\n', '');
        },
      );
      expect(font, 'DejaVu Sans');
    });

    test('returns null on non-zero exit code', () {
      final font = resolveLinuxDefaultFont(
        isLinux: true,
        runSync: (_, _) => ProcessResult(0, 1, 'DejaVu Sans', 'error'),
      );
      expect(font, isNull);
    });

    test('returns null on non-String stdout', () {
      final font = resolveLinuxDefaultFont(
        isLinux: true,
        runSync: (_, _) => ProcessResult(0, 0, <int>[65, 66], ''),
      );
      expect(font, isNull);
    });

    test('returns null gracefully when fc-match throws', () {
      final font = resolveLinuxDefaultFont(
        isLinux: true,
        runSync: (_, _) => throw const ProcessException('fc-match', []),
      );
      expect(font, isNull);
    });
  });
}
