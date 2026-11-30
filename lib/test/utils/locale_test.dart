import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:rune/l10n/app_localizations.dart';
import 'package:rune/utils/locale.dart';

void main() {
  group('resolveAppLocale', () {
    test('falls back to English when preferredLocales is null or empty', () {
      expect(
        resolveAppLocale(null, AppLocalizations.supportedLocales),
        const Locale('en'),
      );
      expect(
        resolveAppLocale(const [], AppLocalizations.supportedLocales),
        const Locale('en'),
      );
    });

    test('falls back to English for POSIX C/POSIX and unsupported locales', () {
      expect(
        resolveAppLocale(
          const [Locale('C')],
          AppLocalizations.supportedLocales,
        ),
        const Locale('en'),
      );
      expect(
        resolveAppLocale(
          const [Locale('POSIX')],
          AppLocalizations.supportedLocales,
        ),
        const Locale('en'),
      );
      expect(
        resolveAppLocale(
          const [Locale('es', 'ES')],
          AppLocalizations.supportedLocales,
        ),
        const Locale('en'),
      );
    });

    test('matches later supported locale in preferred list', () {
      expect(
        resolveAppLocale(
          const [Locale('es', 'ES'), Locale('ja', 'JP')],
          AppLocalizations.supportedLocales,
        ),
        const Locale('ja'),
      );
    });

    test('preserves exact and regional matching for supported locales', () {
      expect(
        resolveAppLocale(
          const [Locale('en', 'US')],
          AppLocalizations.supportedLocales,
        ),
        const Locale('en'),
      );
      expect(
        resolveAppLocale(
          const [Locale('en', 'EO')],
          AppLocalizations.supportedLocales,
        ),
        const Locale('en', 'EO'),
      );
      expect(
        resolveAppLocale(
          const [Locale('de', 'DE')],
          AppLocalizations.supportedLocales,
        ),
        const Locale('de'),
      );
      expect(
        resolveAppLocale(
          [
            Locale.fromSubtags(
              languageCode: 'zh',
              scriptCode: 'Hans',
              countryCode: 'CN',
            ),
          ],
          AppLocalizations.supportedLocales,
        ),
        Locale.fromSubtags(languageCode: 'zh', scriptCode: 'Hans'),
      );
      expect(
        resolveAppLocale(
          [
            Locale.fromSubtags(
              languageCode: 'zh',
              scriptCode: 'Hant',
              countryCode: 'TW',
            ),
          ],
          AppLocalizations.supportedLocales,
        ),
        Locale.fromSubtags(
          languageCode: 'zh',
          scriptCode: 'Hant',
          countryCode: 'TW',
        ),
      );
    });

    test('falls back to first supported locale if English is absent', () {
      expect(
        resolveAppLocale(const [Locale('es')], const [
          Locale('fr'),
          Locale('de'),
        ]),
        const Locale('fr'),
      );
    });
  });

  group('FluentApp localeListResolutionCallback', () {
    testWidgets('resolves POSIX C platform locale to English', (tester) async {
      tester.platformDispatcher.localesTestValue = const [Locale('C')];
      addTearDown(tester.platformDispatcher.clearLocalesTestValue);

      late Locale resolved;
      await tester.pumpWidget(
        FluentApp(
          localizationsDelegates: AppLocalizations.localizationsDelegates,
          supportedLocales: AppLocalizations.supportedLocales,
          localeListResolutionCallback: resolveAppLocale,
          home: Builder(
            builder: (context) {
              resolved = Localizations.localeOf(context);
              return const SizedBox.shrink();
            },
          ),
        ),
      );

      expect(resolved, const Locale('en'));
    });

    testWidgets('resolves unsupported platform locale to English', (
      tester,
    ) async {
      tester.platformDispatcher.localesTestValue = const [Locale('es', 'ES')];
      addTearDown(tester.platformDispatcher.clearLocalesTestValue);

      late Locale resolved;
      await tester.pumpWidget(
        FluentApp(
          localizationsDelegates: AppLocalizations.localizationsDelegates,
          supportedLocales: AppLocalizations.supportedLocales,
          localeListResolutionCallback: resolveAppLocale,
          home: Builder(
            builder: (context) {
              resolved = Localizations.localeOf(context);
              return const SizedBox.shrink();
            },
          ),
        ),
      );

      expect(resolved, const Locale('en'));
    });

    testWidgets('respects explicit FluentApp locale override', (tester) async {
      tester.platformDispatcher.localesTestValue = const [Locale('C')];
      addTearDown(tester.platformDispatcher.clearLocalesTestValue);

      late Locale resolved;
      await tester.pumpWidget(
        FluentApp(
          locale: const Locale('de'),
          localizationsDelegates: AppLocalizations.localizationsDelegates,
          supportedLocales: AppLocalizations.supportedLocales,
          localeListResolutionCallback: resolveAppLocale,
          home: Builder(
            builder: (context) {
              resolved = Localizations.localeOf(context);
              return const SizedBox.shrink();
            },
          ),
        ),
      );

      expect(resolved, const Locale('de'));
    });
  });
}
