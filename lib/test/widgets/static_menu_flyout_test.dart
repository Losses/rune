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

  group('symmetric padding and submenu behavior', () {
    Future<void> openMenuViaController(
      WidgetTester tester, {
      required _TestPlaybackStatusProvider status,
      required GlobalKey mainKey,
      required GlobalKey playbackKey,
      required Offset position,
      required List<MenuFlyoutItemBase> items,
    }) async {
      final controller = FlyoutController();
      addTearDown(controller.dispose);

      await tester.pumpWidget(
        ChangeNotifierProvider<PlaybackStatusProvider>.value(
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
                  bottom: 0,
                  height: 80,
                  child: RepaintBoundary(
                    key: playbackKey,
                    child: const ColoredBox(color: Color(0xFF181818)),
                  ),
                ),
                Center(
                  child: FlyoutTarget(
                    controller: controller,
                    child: const SizedBox(width: 24, height: 24),
                  ),
                ),
              ],
            ),
          ),
        ),
      );
      await tester.pumpAndSettle();

      controller.showFlyout<void>(
        position: position,
        barrierDismissible: true,
        transitionDuration: Duration.zero,
        builder: (context) => StaticMenuFlyout(
          pathOverride: '/library',
          mainContentKey: mainKey,
          playbackControllerKey: playbackKey,
          items: items,
        ),
      );
      await tester.pumpAndSettle();
    }

    testWidgets(
      'applies symmetric 8.0 px padding on all sides for parent and nested submenus',
      (tester) async {
        final status = _TestPlaybackStatusProvider(
          initialState: PlaybackState.stopped,
        );
        addTearDown(status.dispose);
        final mainKey = GlobalKey();
        final playbackKey = GlobalKey();

        await openMenuViaController(
          tester,
          status: status,
          mainKey: mainKey,
          playbackKey: playbackKey,
          position: const Offset(200, 120),
          items: [
            MenuFlyoutItem(
              text: const Text('Play now'),
              onPressed: () {},
            ),
            const MenuFlyoutSeparator(),
            MenuFlyoutSubItem(
              text: const Text('Export as'),
              showHoverDelay: const Duration(milliseconds: 50),
              items: (context) => [
                MenuFlyoutItem(
                  text: const Text('New playlist'),
                  onPressed: () {},
                ),
                MenuFlyoutItem(
                  text: const Text('M3U file'),
                  onPressed: () {},
                ),
              ],
            ),
          ],
        );

        final parentBox = tester.getRect(find.byType(StaticFlyoutContent).first);
        final parentItems = tester.widgetList<FlyoutListTile>(
          find.byType(FlyoutListTile),
        );
        final firstTileRect = tester.getRect(
          find.byWidget(parentItems.first),
        );
        final lastTileRect = tester.getRect(
          find.byWidget(parentItems.last),
        );

        // StaticFlyoutContent's default shape adds a 0.25 px hairline border
        // on all four sides around the 8.0 px inner padding.
        const double expectedInset = 8.25;
        expect(firstTileRect.top - parentBox.top, expectedInset);
        expect(parentBox.bottom - lastTileRect.bottom, expectedInset);
        expect(firstTileRect.left - parentBox.left, expectedInset);
        expect(parentBox.right - firstTileRect.right, expectedInset);

        // Separator has symmetric 4.0 px spacing above and below.
        final sepRect = tester.getRect(find.byType(Divider));
        expect(sepRect.top - firstTileRect.bottom, 4.0);
        expect(lastTileRect.top - sepRect.bottom, 4.0);

        // Open nested submenu by hovering.
        final gesture = await tester.createGesture(
          kind: PointerDeviceKind.mouse,
        );
        await gesture.addPointer(location: Offset.zero);
        addTearDown(gesture.removePointer);
        await gesture.moveTo(tester.getCenter(find.text('Export as')));
        await tester.pump(const Duration(milliseconds: 80));
        await tester.pumpAndSettle();

        expect(find.text('New playlist'), findsOneWidget);
        expect(find.byType(StaticFlyoutContent), findsNWidgets(2));

        final subBox = tester.getRect(find.byType(StaticFlyoutContent).last);
        final newPlaylistTile = tester.getRect(
          find.ancestor(
            of: find.text('New playlist'),
            matching: find.byType(FlyoutListTile),
          ),
        );
        final m3uTile = tester.getRect(
          find.ancestor(
            of: find.text('M3U file'),
            matching: find.byType(FlyoutListTile),
          ),
        );

        expect(newPlaylistTile.top - subBox.top, expectedInset);
        expect(subBox.bottom - m3uTile.bottom, expectedInset);
        expect(newPlaylistTile.left - subBox.left, expectedInset);
        expect(subBox.right - newPlaylistTile.right, expectedInset);
        expect(m3uTile.top - newPlaylistTile.bottom, 4.0);
      },
    );

    testWidgets(
      'hovering another item outside safe triangle closes submenu',
      (tester) async {
        final status = _TestPlaybackStatusProvider(
          initialState: PlaybackState.stopped,
        );
        addTearDown(status.dispose);
        final mainKey = GlobalKey();
        final playbackKey = GlobalKey();

        await openMenuViaController(
          tester,
          status: status,
          mainKey: mainKey,
          playbackKey: playbackKey,
          position: const Offset(180, 120),
          items: [
            MenuFlyoutItem(
              text: const Text('Top item'),
              onPressed: () {},
            ),
            MenuFlyoutSubItem(
              text: const Text('More options'),
              showHoverDelay: const Duration(milliseconds: 50),
              items: (context) => [
                MenuFlyoutItem(
                  text: const Text('Sub action A'),
                  onPressed: () {},
                ),
                MenuFlyoutItem(
                  text: const Text('Sub action B'),
                  onPressed: () {},
                ),
                MenuFlyoutItem(
                  text: const Text('Sub action C'),
                  onPressed: () {},
                ),
              ],
            ),
            MenuFlyoutItem(
              text: const Text('Bottom item'),
              onPressed: () {},
            ),
          ],
        );

        final gesture = await tester.createGesture(
          kind: PointerDeviceKind.mouse,
        );
        await gesture.addPointer(location: Offset.zero);
        addTearDown(gesture.removePointer);

        await gesture.moveTo(tester.getCenter(find.text('More options')));
        await tester.pump(const Duration(milliseconds: 80));
        await tester.pumpAndSettle();
        expect(find.text('Sub action A'), findsOneWidget);

        // Move to Top item on the left (outside safe triangle).
        final topRect = tester.getRect(find.text('Top item'));
        await gesture.moveTo(Offset(topRect.left + 4, topRect.center.dy));
        await tester.pumpAndSettle();

        expect(find.text('Sub action A'), findsNothing);
      },
    );

    testWidgets(
      'safe triangle keeps submenu open while moving diagonally and closes on pause timeout',
      (tester) async {
        final status = _TestPlaybackStatusProvider(
          initialState: PlaybackState.stopped,
        );
        addTearDown(status.dispose);
        final mainKey = GlobalKey();
        final playbackKey = GlobalKey();

        await openMenuViaController(
          tester,
          status: status,
          mainKey: mainKey,
          playbackKey: playbackKey,
          position: const Offset(120, 120),
          items: [
            MenuFlyoutSubItem(
              text: const Text('Add to'),
              showHoverDelay: const Duration(milliseconds: 50),
              items: (context) => [
                MenuFlyoutItem(
                  text: const Text('Playlist 1'),
                  onPressed: () {},
                ),
                MenuFlyoutItem(
                  text: const Text('Playlist 2'),
                  onPressed: () {},
                ),
                MenuFlyoutItem(
                  text: const Text('Playlist 3'),
                  onPressed: () {},
                ),
                MenuFlyoutItem(
                  text: const Text('Playlist 4'),
                  onPressed: () {},
                ),
              ],
            ),
            MenuFlyoutItem(
              text: const Text('Middle item'),
              onPressed: () {},
            ),
            MenuFlyoutItem(
              text: const Text('Last item'),
              onPressed: () {},
            ),
          ],
        );

        final gesture = await tester.createGesture(
          kind: PointerDeviceKind.mouse,
        );
        await gesture.addPointer(location: Offset.zero);
        addTearDown(gesture.removePointer);

        // Anchor pointer inside the left side of the subitem.
        final addToRect = tester.getRect(
          find.ancestor(
            of: find.text('Add to'),
            matching: find.byType(FlyoutListTile),
          ),
        );
        final anchor = Offset(addToRect.left + 12, addToRect.center.dy);
        await gesture.moveTo(anchor);
        await tester.pump(const Duration(milliseconds: 80));
        await tester.pumpAndSettle();
        expect(find.text('Playlist 1'), findsOneWidget);

        // Move slightly inside subitem to record the safe triangle anchor.
        await gesture.moveTo(Offset(anchor.dx + 4, anchor.dy));
        await tester.pump();

        // Move diagonally into the bottom-right region of the parent menu
        // within the safe triangle pointing toward the tall submenu.
        final subRect = tester.getRect(find.byType(StaticFlyoutContent).last);
        final trianglePoint = Offset(
          addToRect.right - 2,
          (anchor.dy + subRect.bottom) / 2,
        );
        await gesture.moveTo(trianglePoint);
        await tester.pump(const Duration(milliseconds: 100));

        // Still open during the 250ms grace window.
        expect(find.text('Playlist 1'), findsOneWidget);

        // Pausing inside the safe triangle without entering the submenu closes
        // it after the 250ms grace timeout.
        await tester.pump(const Duration(milliseconds: 220));
        await tester.pumpAndSettle();
        expect(find.text('Playlist 1'), findsNothing);
      },
    );

    testWidgets(
      'moving pointer out of parent menu into empty space closes submenu after grace timeout',
      (tester) async {
        final status = _TestPlaybackStatusProvider(
          initialState: PlaybackState.stopped,
        );
        addTearDown(status.dispose);
        final mainKey = GlobalKey();
        final playbackKey = GlobalKey();

        await openMenuViaController(
          tester,
          status: status,
          mainKey: mainKey,
          playbackKey: playbackKey,
          position: const Offset(200, 140),
          items: [
            MenuFlyoutSubItem(
              text: const Text('Share'),
              showHoverDelay: const Duration(milliseconds: 50),
              items: (context) => [
                MenuFlyoutItem(
                  text: const Text('Copy link'),
                  onPressed: () {},
                ),
              ],
            ),
          ],
        );

        final gesture = await tester.createGesture(
          kind: PointerDeviceKind.mouse,
        );
        await gesture.addPointer(location: Offset.zero);
        addTearDown(gesture.removePointer);

        await gesture.moveTo(tester.getCenter(find.text('Share')));
        await tester.pump(const Duration(milliseconds: 80));
        await tester.pumpAndSettle();
        expect(find.text('Copy link'), findsOneWidget);

        // Exit parent menu into empty space away from submenu.
        await gesture.moveTo(const Offset(10, 10));
        await tester.pump(const Duration(milliseconds: 100));
        // Still within 200ms exit grace period.
        expect(find.text('Copy link'), findsOneWidget);

        // After grace timeout expires, submenu closes.
        await tester.pump(const Duration(milliseconds: 160));
        await tester.pumpAndSettle();
        expect(find.text('Copy link'), findsNothing);
      },
    );
  });
}
