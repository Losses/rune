import 'dart:ui' show PointerDeviceKind;

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';

import '../../bindings/bindings.dart';
import '../../providers/status.dart';
import '../../widgets/playback_controller/static_menu_flyout.dart';

class _TestPlaybackStatusProvider extends ChangeNotifier
    implements PlaybackStatusProvider {
  _TestPlaybackStatusProvider({
    PlaybackState initialState = PlaybackState.stopped,
  }) {
    playbackStatus.state = initialState;
  }

  @override
  final PlaybackStatusState playbackStatus = PlaybackStatusState();

  @override
  bool get notReady => false;

  void setState(PlaybackState state) {
    playbackStatus.state = state;
    notifyListeners();
  }

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

Widget _buildHarness({
  required _TestPlaybackStatusProvider status,
  required Widget flyout,
  required GlobalKey mainKey,
  required GlobalKey playbackKey,
  Key? flyoutKey,
  Brightness brightness = Brightness.dark,
}) {
  return ChangeNotifierProvider<PlaybackStatusProvider>.value(
    value: status,
    child: FluentApp(
      theme: FluentThemeData(brightness: brightness),
      home: Stack(
        children: [
          Positioned.fill(
            child: RepaintBoundary(
              key: mainKey,
              child: const ColoredBox(color: Color(0xFF202020)),
            ),
          ),
          Positioned(
            left: 0,
            right: 0,
            bottom: 0,
            height: 80,
            child: RepaintBoundary(
              key: playbackKey,
              child: const ColoredBox(color: Color(0xFF181818)),
            ),
          ),
          Align(
            alignment: Alignment.bottomRight,
            child: Padding(
              padding: const EdgeInsets.only(right: 16, bottom: 72),
              child: MenuInfoProvider(
                builder: (context, _, _, _) => Flyout(
                  key: flyoutKey,
                  builder: (context) => Container(
                    constraints: const BoxConstraints(maxWidth: 200),
                    child: flyout,
                  ),
                ),
              ),
            ),
          ),
        ],
      ),
    ),
  );
}

List<MenuFlyoutItem> _sampleItems({VoidCallback? onFirstTap}) => [
  MenuFlyoutItem(
    leading: const Icon(FluentIcons.playlist_music),
    text: const Text('Playlist'),
    onPressed: onFirstTap ?? () {},
  ),
  MenuFlyoutItem(
    leading: const Icon(FluentIcons.settings),
    text: const Text('Settings'),
    onPressed: () {},
  ),
  MenuFlyoutItem(
    leading: const Icon(FluentIcons.info),
    text: const Text('About'),
    onPressed: () {},
  ),
];

void main() {
  testWidgets('matches MenuFlyout item layout geometry exactly (0.0 px diff)', (
    tester,
  ) async {
    final status = _TestPlaybackStatusProvider(
      initialState: PlaybackState.stopped,
    );
    addTearDown(status.dispose);
    final mainKey = GlobalKey();
    final playbackKey = GlobalKey();

    await tester.pumpWidget(
      _buildHarness(
        status: status,
        mainKey: mainKey,
        playbackKey: playbackKey,
        flyoutKey: const ValueKey('base-menu-flyout'),
        flyout: MenuFlyout(items: _sampleItems()),
      ),
    );
    await tester.pumpAndSettle();

    final baseRects = <String, Rect>{
      'Playlist': tester.getRect(find.text('Playlist')),
      'Settings': tester.getRect(find.text('Settings')),
      'About': tester.getRect(find.text('About')),
      'Box': tester.getRect(find.byType(MenuFlyout)),
    };

    // Unmount so StaticMenuFlyout runs against a clean widget tree.
    await tester.pumpWidget(const SizedBox.shrink());
    await tester.pump();

    await tester.pumpWidget(
      _buildHarness(
        status: status,
        mainKey: mainKey,
        playbackKey: playbackKey,
        flyoutKey: const ValueKey('static-menu-flyout'),
        flyout: StaticMenuFlyout(
          pathOverride: '/library',
          mainContentKey: mainKey,
          playbackControllerKey: playbackKey,
          items: _sampleItems(),
        ),
      ),
    );
    await tester.pumpAndSettle();

    expect(
      tester.getRect(find.byType(StaticMenuFlyout)),
      baseRects['Box'],
    );
    for (final label in ['Playlist', 'Settings', 'About']) {
      expect(
        tester.getRect(find.text(label)),
        baseRects[label],
        reason: '$label rect must match plain MenuFlyout with 0.0px offset',
      );
    }
  });

  testWidgets('does not cache when paused or on non-eligible routes', (
    tester,
  ) async {
    final status = _TestPlaybackStatusProvider(
      initialState: PlaybackState.paused,
    );
    addTearDown(status.dispose);
    final mainKey = GlobalKey();
    final playbackKey = GlobalKey();
    final events = <bool>[];

    await tester.pumpWidget(
      _buildHarness(
        status: status,
        mainKey: mainKey,
        playbackKey: playbackKey,
        flyout: StaticMenuFlyout(
          pathOverride: '/library',
          mainContentKey: mainKey,
          playbackControllerKey: playbackKey,
          onCacheStateChanged: events.add,
          items: _sampleItems(),
        ),
      ),
    );
    await tester.pump(const Duration(seconds: 2));
    expect(events, isEmpty);
    expect(find.byType(BackdropFilter), findsOneWidget);

    status.setState(PlaybackState.playing);
    await tester.pumpWidget(
      _buildHarness(
        status: status,
        mainKey: mainKey,
        playbackKey: playbackKey,
        flyout: StaticMenuFlyout(
          pathOverride: '/visualizer',
          mainContentKey: mainKey,
          playbackControllerKey: playbackKey,
          onCacheStateChanged: events.add,
          items: _sampleItems(),
        ),
      ),
    );
    await tester.pump(const Duration(seconds: 2));
    expect(events, isEmpty);
    expect(find.byType(BackdropFilter), findsOneWidget);
  });

  testWidgets('caches after idle while playing and preserves first tap', (
    tester,
  ) async {
    final status = _TestPlaybackStatusProvider(
      initialState: PlaybackState.playing,
    );
    addTearDown(status.dispose);
    final mainKey = GlobalKey();
    final playbackKey = GlobalKey();
    var tapCount = 0;
    final events = <bool>[];

    await tester.pumpWidget(
      _buildHarness(
        status: status,
        mainKey: mainKey,
        playbackKey: playbackKey,
        flyout: StaticMenuFlyout(
          pathOverride: '/library',
          mainContentKey: mainKey,
          playbackControllerKey: playbackKey,
          settleDelay: const Duration(milliseconds: 50),
          onCacheStateChanged: events.add,
          items: _sampleItems(onFirstTap: () => tapCount++),
        ),
      ),
    );

    // Wait for initial paint and settle timer.
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 80));
    await tester.runAsync(() async {
      await Future<void>.delayed(const Duration(milliseconds: 50));
    });
    await tester.pump();

    expect(events, contains(true));
    expect(find.byType(BackdropFilter), findsNothing);
    expect(find.byType(RawImage), findsOneWidget);

    // First tap must invalidate cache synchronously AND fire onPressed.
    await tester.tap(find.text('Playlist'));
    await tester.pump();
    expect(tapCount, 1);
    expect(events.last, isFalse);
    expect(find.byType(BackdropFilter), findsOneWidget);
    // Drain HoverButton's 100ms visual press-release timer before teardown.
    await tester.pump(const Duration(milliseconds: 120));
  });

  testWidgets('invalidates on hover and on invalidationKey change', (
    tester,
  ) async {
    final status = _TestPlaybackStatusProvider(
      initialState: PlaybackState.playing,
    );
    addTearDown(status.dispose);
    final mainKey = GlobalKey();
    final playbackKey = GlobalKey();
    final events = <bool>[];

    Widget buildWithKey(Object key) => _buildHarness(
      status: status,
      mainKey: mainKey,
      playbackKey: playbackKey,
      flyout: StaticMenuFlyout(
        pathOverride: '/library',
        mainContentKey: mainKey,
        playbackControllerKey: playbackKey,
        settleDelay: const Duration(milliseconds: 50),
        invalidationKey: key,
        onCacheStateChanged: events.add,
        items: _sampleItems(),
      ),
    );

    await tester.pumpWidget(buildWithKey('v1'));
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 80));
    await tester.runAsync(() async {
      await Future<void>.delayed(const Duration(milliseconds: 50));
    });
    await tester.pump();
    expect(events.last, isTrue);

    // Hover invalidates immediately.
    final gesture = await tester.createGesture(kind: PointerDeviceKind.mouse);
    await gesture.addPointer(location: Offset.zero);
    addTearDown(gesture.removePointer);
    await gesture.moveTo(tester.getCenter(find.text('Settings')));
    await tester.pump();
    expect(events.last, isFalse);

    // Re-cache, then invalidate via invalidationKey.
    await tester.pump(const Duration(milliseconds: 80));
    await tester.runAsync(() async {
      await Future<void>.delayed(const Duration(milliseconds: 50));
    });
    await tester.pump();
    expect(events.last, isTrue);

    await tester.pumpWidget(buildWithKey('v2'));
    await tester.pump();
    expect(events.last, isFalse);
  });
}
