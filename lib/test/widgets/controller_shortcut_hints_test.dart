import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:rune/l10n/app_localizations.dart';
import 'package:rune/providers/full_screen.dart';
import 'package:rune/providers/status.dart';
import 'package:rune/providers/visualizer_scenes.dart';
import 'package:rune/utils/platform.dart';
import 'package:rune/widgets/playback_controller/constants/controller_items.dart';

class _StatusProvider extends ChangeNotifier implements PlaybackStatusProvider {
  @override
  final PlaybackStatusState playbackStatus = PlaybackStatusState();

  @override
  bool get notReady => false;

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

class _FullScreenProvider extends ChangeNotifier implements FullScreenProvider {
  @override
  bool get isFullScreen => false;

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

class _VisualizerScenesProvider extends ChangeNotifier
    implements VisualizerScenesProvider {
  @override
  bool get showVisualizer => false;

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

const _shortcutEntryIds = <String>[
  'previous',
  'toggle',
  'next',
  'playlist',
  'cover_wall',
  'lyric',
  'fullscreen',
];

Map<String, Future<MenuFlyoutItem>> _startFlyoutBuilders(BuildContext context) {
  return <String, Future<MenuFlyoutItem>>{
    for (final id in _shortcutEntryIds)
      id: controllerItems
          .firstWhere((e) => e.id == id)
          .flyoutEntryBuilder(context),
  };
}

Future<Map<String, Widget>> _buildFlyoutLabels(
  WidgetTester tester, {
  IosDevice? device,
}) async {
  debugIosDevice = device;
  addTearDown(() => debugIosDevice = null);

  final status = _StatusProvider();
  final fullScreen = _FullScreenProvider();
  final visualizer = _VisualizerScenesProvider();
  addTearDown(status.dispose);
  addTearDown(fullScreen.dispose);
  addTearDown(visualizer.dispose);

  const hostKey = ValueKey('shortcut-hints-host');
  await tester.pumpWidget(
    MultiProvider(
      providers: [
        ChangeNotifierProvider<PlaybackStatusProvider>.value(value: status),
        ChangeNotifierProvider<FullScreenProvider>.value(value: fullScreen),
        ChangeNotifierProvider<VisualizerScenesProvider>.value(
          value: visualizer,
        ),
      ],
      child: const FluentApp(
        localizationsDelegates: AppLocalizations.localizationsDelegates,
        supportedLocales: AppLocalizations.supportedLocales,
        locale: Locale('en'),
        home: SizedBox.shrink(key: hostKey),
      ),
    ),
  );

  final futures = _startFlyoutBuilders(tester.element(find.byKey(hostKey)));
  final labels = <String, Widget>{
    for (final MapEntry(:key, :value) in futures.entries)
      key: (await value).text,
  };

  await tester.pumpWidget(
    FluentApp(
      home: Column(
        children: [
          for (final MapEntry(:key, :value) in labels.entries)
            KeyedSubtree(key: ValueKey(key), child: value),
        ],
      ),
    ),
  );

  return labels;
}

void main() {
  testWidgets(
    'renders desktop shortcut hints on Windows',
    variant: TargetPlatformVariant.only(TargetPlatform.windows),
    (tester) async {
      await _buildFlyoutLabels(tester);

      const expected = <String, String>{
        'previous': 'Ctrl+←',
        'toggle': 'Ctrl+P',
        'next': 'Ctrl+→',
        'playlist': 'Ctrl+Q',
        'cover_wall': 'Alt+N',
        'lyric': 'Ctrl+L',
        'fullscreen': 'F11',
      };

      for (final MapEntry(:key, :value) in expected.entries) {
        final scope = find.byKey(ValueKey(key));
        final shortcutFinder = find.descendant(
          of: scope,
          matching: find.byType(ShortcutText),
        );
        expect(shortcutFinder, findsOneWidget, reason: key);
        expect(tester.widget<ShortcutText>(shortcutFinder).text, value);
      }
    },
  );

  testWidgets(
    'renders macOS desktop shortcut hints',
    variant: TargetPlatformVariant.only(TargetPlatform.macOS),
    (tester) async {
      await _buildFlyoutLabels(tester);

      const expected = <String, String>{
        'previous': 'Ctrl+←',
        'toggle': 'Ctrl+P',
        'next': 'Ctrl+→',
        'playlist': 'Ctrl+Q',
        'cover_wall': '⌥+N',
        'lyric': 'Ctrl+L',
        'fullscreen': 'F11',
      };

      for (final MapEntry(:key, :value) in expected.entries) {
        final scope = find.byKey(ValueKey(key));
        final shortcutFinder = find.descendant(
          of: scope,
          matching: find.byType(ShortcutText),
        );
        expect(shortcutFinder, findsOneWidget, reason: key);
        expect(tester.widget<ShortcutText>(shortcutFinder).text, value);
      }
    },
  );

  for (final device in [IosDevice.iPad, IosDevice.mac]) {
    testWidgets(
      'renders Apple modifier hints and omits F11 ShortcutText on iOS ($device)',
      variant: TargetPlatformVariant.only(TargetPlatform.iOS),
      (tester) async {
        final labels = await _buildFlyoutLabels(tester, device: device);

        const expected = <String, String>{
          'previous': '⌃+←',
          'toggle': '⌃+P',
          'next': '⌃+→',
          'playlist': '⌃+Q',
          'cover_wall': '⌥+N',
          'lyric': '⌃+L',
        };

        for (final MapEntry(:key, :value) in expected.entries) {
          final scope = find.byKey(ValueKey(key));
          final shortcutFinder = find.descendant(
            of: scope,
            matching: find.byType(ShortcutText),
          );
          expect(shortcutFinder, findsOneWidget, reason: '$key on $device');
          expect(tester.widget<ShortcutText>(shortcutFinder).text, value);
        }

        final fullscreenScope = find.byKey(const ValueKey('fullscreen'));
        expect(
          find.descendant(
            of: fullscreenScope,
            matching: find.byType(ShortcutText),
          ),
          findsNothing,
        );
        expect(labels['fullscreen'], isA<Text>());
      },
    );
  }

  for (final (label, platform, device) in <(String, TargetPlatform, IosDevice?)>[
    ('iPhone', TargetPlatform.iOS, IosDevice.iPhone),
    ('iOS (undetected)', TargetPlatform.iOS, null),
    ('Android', TargetPlatform.android, null),
  ]) {
    testWidgets(
      'omits all ShortcutText widgets on $label',
      variant: TargetPlatformVariant.only(platform),
      (tester) async {
        final labels = await _buildFlyoutLabels(tester, device: device);

        expect(find.byType(ShortcutText), findsNothing);
        for (final id in _shortcutEntryIds) {
          expect(labels[id], isA<Text>(), reason: '$id on $label');
        }
      },
    );
  }
}
