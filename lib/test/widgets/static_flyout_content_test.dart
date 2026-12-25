import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/rendering.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';

import '../../bindings/bindings.dart';
import '../../providers/status.dart';
import '../../widgets/playback_controller/static_menu_flyout.dart';
import '../../widgets/router/static_content_snapshot.dart';

class _TestPlaybackStatusProvider extends ChangeNotifier
    implements PlaybackStatusProvider {
  _TestPlaybackStatusProvider({
    PlaybackState initialState = PlaybackState.playing,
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
  required GlobalKey navKey,
  required GlobalKey playbackKey,
  Alignment alignment = Alignment.centerRight,
  EdgeInsets padding = const EdgeInsets.only(right: 16, bottom: 160),
}) {
  return ChangeNotifierProvider<PlaybackStatusProvider>.value(
    value: status,
    child: FluentApp(
      theme: FluentThemeData(brightness: Brightness.dark),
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
            top: 0,
            height: 48,
            child: RepaintBoundary(
              key: navKey,
              child: const ColoredBox(color: Color(0xFF1A1A1A)),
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
            alignment: alignment,
            child: Padding(padding: padding, child: flyout),
          ),
        ],
      ),
    ),
  );
}

void main() {
  test('isEligibleStaticFlyoutRoute allows static pages and excludes GL routes', () {
    expect(isEligibleStaticFlyoutRoute('/library'), isTrue);
    expect(isEligibleStaticFlyoutRoute('/search'), isTrue);
    expect(isEligibleStaticFlyoutRoute('/mixes'), isTrue);
    expect(isEligibleStaticFlyoutRoute('/settings'), isTrue);
    expect(isEligibleStaticFlyoutRoute('/settings/theme'), isTrue);
    expect(isEligibleStaticFlyoutRoute('/lyrics'), isFalse);
    expect(isEligibleStaticFlyoutRoute('/lyrics/detail'), isFalse);
    expect(isEligibleStaticFlyoutRoute('/cover_wall'), isFalse);
    expect(isEligibleStaticFlyoutRoute('/visualizer'), isFalse);
    expect(isEligibleStaticFlyoutRoute('/history/cosmos'), isFalse);
    expect(isEligibleStaticFlyoutRoute(null), isFalse);
  });

  testWidgets('matches FlyoutContent geometry (0.0 px diff) and single shadow', (
    tester,
  ) async {
    final status = _TestPlaybackStatusProvider(
      initialState: PlaybackState.stopped,
    );
    addTearDown(status.dispose);
    final mainKey = GlobalKey();
    final navKey = GlobalKey();
    final playbackKey = GlobalKey();

    await tester.pumpWidget(
      _buildHarness(
        status: status,
        mainKey: mainKey,
        navKey: navKey,
        playbackKey: playbackKey,
        flyout: const FlyoutContent(
          child: SizedBox(width: 240, height: 120, child: Text('Queue Body')),
        ),
      ),
    );
    await tester.pumpAndSettle();

    final baseBox = tester.getRect(find.byType(FlyoutContent));
    final baseText = tester.getRect(find.text('Queue Body'));

    await tester.pumpWidget(
      _buildHarness(
        status: status,
        mainKey: mainKey,
        navKey: navKey,
        playbackKey: playbackKey,
        flyout: StaticFlyoutContent(
          pathOverride: '/search',
          mainContentKey: mainKey,
          navigationBarKey: navKey,
          playbackControllerKey: playbackKey,
          child: const SizedBox(
            width: 240,
            height: 120,
            child: Text('Queue Body'),
          ),
        ),
      ),
    );
    await tester.pumpAndSettle();

    expect(tester.getRect(find.byType(StaticFlyoutContent)), baseBox);
    expect(tester.getRect(find.text('Queue Body')), baseText);

    // Ensure no duplicate BoxShadow is attached to DecoratedBox under PhysicalModel.
    final decoratedBoxes = tester.widgetList<DecoratedBox>(
      find.descendant(
        of: find.byType(StaticFlyoutContent),
        matching: find.byType(DecoratedBox),
      ),
    );
    for (final box in decoratedBoxes) {
      if (box.decoration is ShapeDecoration) {
        final shapeDecoration = box.decoration as ShapeDecoration;
        expect(shapeDecoration.shadows, anyOf(isNull, isEmpty));
      }
    }
  });

  testWidgets('skips non-overlapping playback bar and keeps cache on scroll', (
    tester,
  ) async {
    final status = _TestPlaybackStatusProvider(
      initialState: PlaybackState.playing,
    );
    addTearDown(status.dispose);
    final mainKey = GlobalKey();
    final navKey = GlobalKey();
    final playbackKey = GlobalKey();
    final events = <bool>[];
    final capturedLayers = <String>[];

    await tester.pumpWidget(
      _buildHarness(
        status: status,
        mainKey: mainKey,
        navKey: navKey,
        playbackKey: playbackKey,
        alignment: Alignment.topRight,
        padding: const EdgeInsets.only(top: 160, right: 16),
        flyout: StaticFlyoutContent(
          pathOverride: '/search',
          mainContentKey: mainKey,
          navigationBarKey: navKey,
          playbackControllerKey: playbackKey,
          invalidateOnChildInteraction: false,
          settleDelay: const Duration(milliseconds: 50),
          onCacheStateChanged: events.add,
          onLayerCaptured: capturedLayers.add,
          child: SizedBox(
            width: 220,
            height: 180,
            child: ListView.builder(
              itemCount: 30,
              itemBuilder: (context, index) => Semantics(
                label: 'Track $index',
                child: SizedBox(height: 40, child: Text('Track $index')),
              ),
            ),
          ),
        ),
      ),
    );

    await tester.pump();
    await tester.pump(const Duration(milliseconds: 80));
    await tester.runAsync(() async {
      await Future<void>.delayed(const Duration(milliseconds: 60));
    });
    await tester.pump();

    expect(events, contains(true));
    expect(capturedLayers, contains('mainContent'));
    expect(capturedLayers, isNot(contains('playbackController')));
    expect(capturedLayers, isNot(contains('navigationBar')));
    expect(find.byType(BackdropFilter), findsNothing);
    expect(find.byType(RawImage), findsOneWidget);

    // Scrolling must not invalidate the cached backdrop.
    await tester.drag(find.byType(ListView), const Offset(0, -120));
    await tester.pump();
    expect(events.last, isTrue);
    expect(find.byType(BackdropFilter), findsNothing);
    expect(find.bySemanticsLabel('Track 0'), findsNothing);
    expect(find.byType(Semantics), findsWidgets);
  });

  testWidgets('retries capture when boundary has debugNeedsPaint set', (
    tester,
  ) async {
    final status = _TestPlaybackStatusProvider(
      initialState: PlaybackState.playing,
    );
    addTearDown(status.dispose);
    final mainKey = GlobalKey();
    final navKey = GlobalKey();
    final playbackKey = GlobalKey();
    final events = <bool>[];

    await tester.pumpWidget(
      _buildHarness(
        status: status,
        mainKey: mainKey,
        navKey: navKey,
        playbackKey: playbackKey,
        alignment: Alignment.topRight,
        padding: const EdgeInsets.only(top: 160, right: 16),
        flyout: StaticFlyoutContent(
          pathOverride: '/settings/theme',
          mainContentKey: mainKey,
          navigationBarKey: navKey,
          playbackControllerKey: playbackKey,
          settleDelay: const Duration(milliseconds: 40),
          onCacheStateChanged: events.add,
          child: const SizedBox(width: 180, height: 100, child: Text('Settings')),
        ),
      ),
    );

    await tester.pump();
    // Force mainContent dirty right as the settle timer fires.
    final ro = mainKey.currentContext?.findRenderObject();
    if (ro is RenderRepaintBoundary) {
      ro.markNeedsPaint();
    }
    await tester.pump(const Duration(milliseconds: 60));
    await tester.pump();
    await tester.runAsync(() async {
      await Future<void>.delayed(const Duration(milliseconds: 60));
    });
    await tester.pump();

    expect(events, contains(true));
    expect(find.byType(BackdropFilter), findsNothing);
  });

  testWidgets(
    'caches static layers when playback bar in blur margin stays dirty',
    (tester) async {
      final status = _TestPlaybackStatusProvider(
        initialState: PlaybackState.playing,
      );
      addTearDown(status.dispose);
      final mainKey = GlobalKey();
      final navKey = GlobalKey();
      final playbackKey = GlobalKey();
      final events = <bool>[];
      final capturedLayers = <String>[];

      // Position the flyout directly above the 80px playback bar (bottom: 80),
      // so the flyout itself does NOT overlap the bar, but its 90px blur
      // margin DOES overlap it.
      await tester.pumpWidget(
        _buildHarness(
          status: status,
          mainKey: mainKey,
          navKey: navKey,
          playbackKey: playbackKey,
          alignment: Alignment.bottomRight,
          padding: const EdgeInsets.only(right: 16, bottom: 80),
          flyout: StaticFlyoutContent(
            pathOverride: '/library',
            mainContentKey: mainKey,
            navigationBarKey: navKey,
            playbackControllerKey: playbackKey,
            invalidateOnChildInteraction: false,
            settleDelay: const Duration(milliseconds: 40),
            onCacheStateChanged: events.add,
            onLayerCaptured: capturedLayers.add,
            child: const SizedBox(width: 240, height: 140, child: Text('Queue')),
          ),
        ),
      );

      await tester.pump();

      void markPlaybackDirty() {
        final ro = playbackKey.currentContext?.findRenderObject();
        if (ro is RenderRepaintBoundary) {
          ro.markNeedsPaint();
        }
      }

      markPlaybackDirty();
      await tester.pump(const Duration(milliseconds: 50));

      // Keep marking playbackController dirty on each retry frame (simulating
      // 60 Hz FFT/progress repaint inside PlaybackController).
      for (var i = 0; i < 6; i++) {
        markPlaybackDirty();
        await tester.pump(const Duration(milliseconds: 16));
      }

      await tester.runAsync(() async {
        await Future<void>.delayed(const Duration(milliseconds: 60));
      });
      await tester.pump();

      expect(events, contains(true));
      expect(capturedLayers, contains('mainContent'));
      expect(find.byType(BackdropFilter), findsNothing);
      expect(find.byType(RawImage), findsOneWidget);
    },
  );
}
