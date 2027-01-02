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
    test('returns null on non-Linux without invoking query', () {
      var called = false;
      final font = resolveLinuxDefaultFont(
        isLinux: false,
        queryFontconfig: () {
          called = true;
          return 'DejaVu Sans';
        },
      );
      expect(font, isNull);
      expect(called, isFalse);
    });

    test('returns trimmed single family name', () {
      final font = resolveLinuxDefaultFont(
        isLinux: true,
        queryFontconfig: () => '  DejaVu Sans  ',
      );
      expect(font, 'DejaVu Sans');
    });

    test('returns first non-empty family from comma-separated list', () {
      final font = resolveLinuxDefaultFont(
        isLinux: true,
        queryFontconfig: () => 'DejaVu Sans,Fallback\n',
      );
      expect(font, 'DejaVu Sans');
    });

    test('returns null for empty output', () {
      final font = resolveLinuxDefaultFont(
        isLinux: true,
        queryFontconfig: () => '   \n',
      );
      expect(font, isNull);
    });

    test('returns null for null output', () {
      final font = resolveLinuxDefaultFont(
        isLinux: true,
        queryFontconfig: () => null,
      );
      expect(font, isNull);
    });

    test('returns null gracefully when query throws', () {
      final font = resolveLinuxDefaultFont(
        isLinux: true,
        queryFontconfig: () => throw StateError('fontconfig unavailable'),
      );
      expect(font, isNull);
    });

    test('executes in-process Fontconfig lookup safely on Linux', () {
      final font = resolveLinuxDefaultFont();
      if (font != null) {
        expect(font.trim(), isNotEmpty);
        expect(font, isNot(contains(',')));
      }
    }, skip: !Platform.isLinux);
  });
}
