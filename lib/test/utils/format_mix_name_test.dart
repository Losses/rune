import 'package:flutter_test/flutter_test.dart';
import '../../l10n/app_localizations_en.dart';
import '../../l10n/app_localizations_zh.dart';
import '../../utils/format_mix_name.dart';

void main() {
  group('formatMixDisplayName', () {
    final en = AppLocalizationsEn();
    final zh = AppLocalizationsZhHans();

    test('localizes all 13 built-in semantic stations in English and zh-Hans', () {
      final expectedEn = <String, String>{
        '\u200BMorning': 'Morning',
        '\u200BDaytime': 'Daytime',
        '\u200BEvening': 'Evening',
        '\u200BNight': 'Night',
        '\u200BMidnight': 'Midnight',
        '\u200BEnergetic': 'Energetic',
        '\u200BRelax': 'Relax',
        '\u200BUpbeat': 'Upbeat',
        '\u200BMellow': 'Mellow',
        '\u200BLounge': 'Lounge',
        '\u200BEmotional': 'Emotional',
        '\u200BDance': 'Dance',
        '\u200BExtreme': 'Extreme',
      };

      for (final entry in expectedEn.entries) {
        expect(formatMixDisplayName(en, entry.key), entry.value);
        final localizedZh = formatMixDisplayName(zh, entry.key);
        expect(localizedZh, isNot(entry.key));
        expect(localizedZh.isNotEmpty, isTrue);
      }
    });

    test('preserves user mixes and non-station built-in mixes verbatim', () {
      expect(formatMixDisplayName(en, 'Morning'), 'Morning');
      expect(formatMixDisplayName(zh, 'Morning'), 'Morning');
      expect(formatMixDisplayName(en, '\u200BLiked'), '\u200BLiked');
      expect(formatMixDisplayName(en, '\u200BMix 1'), '\u200BMix 1');
    });
  });
}
