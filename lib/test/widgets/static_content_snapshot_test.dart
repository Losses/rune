import 'dart:ui' show PointerDeviceKind;

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';

import '../../bindings/bindings.dart';
import '../../providers/status.dart';
import '../../widgets/router/static_content_snapshot.dart';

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

  void updateTitle(String title) {
    playbackStatus.title = title;
    notifyListeners();
  }

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

Widget _wrap({
  required _TestPlaybackStatusProvider status,
  required String? path,
  required Widget child,
  SnapshotController? controller,
  Brightness brightness = Brightness.light,
}) {
  return ChangeNotifierProvider<PlaybackStatusProvider>.value(
    value: status,
    child: FluentTheme(
      data: FluentThemeData(brightness: brightness),
      child: Directionality(
        textDirection: TextDirection.ltr,
        child: StaticContentSnapshot(
          path: path,
          controller: controller,
          child: child,
        ),
      ),
    ),
  );
}

SnapshotController _findController(WidgetTester tester) =>
    tester.widget<SnapshotWidget>(find.byType(SnapshotWidget)).controller;

void main() {
  testWidgets('does not snapshot when paused or stopped on /library', (
    tester,
  ) async {
    final status = _TestPlaybackStatusProvider(
      initialState: PlaybackState.paused,
    );
    addTearDown(status.dispose);

    await tester.pumpWidget(
      _wrap(status: status, path: '/library', child: const SizedBox.expand()),
    );
    await tester.pump(const Duration(seconds: 2));
    expect(_findController(tester).allowSnapshotting, isFalse);

    status.setState(PlaybackState.stopped);
    await tester.pump(const Duration(seconds: 2));
    expect(_findController(tester).allowSnapshotting, isFalse);
  });

  testWidgets('does not snapshot on excluded routes while playing', (
    tester,
  ) async {
    final status = _TestPlaybackStatusProvider(
      initialState: PlaybackState.playing,
    );
    addTearDown(status.dispose);

    const excluded = [
      '/lyrics',
      '/cover_wall',
      '/visualizer',
      '/search',
      '/mixes',
      '/history',
      '/settings',
      '/',
    ];

    for (final route in excluded) {
      await tester.pumpWidget(
        _wrap(status: status, path: route, child: const SizedBox.expand()),
      );
      await tester.pump(const Duration(seconds: 2));
      expect(
        _findController(tester).allowSnapshotting,
        isFalse,
        reason: 'route $route must never snapshot',
      );
    }
  });

  testWidgets(
    'snapshots after 500ms settle delay when playing on eligible route',
    (tester) async {
      final status = _TestPlaybackStatusProvider(
        initialState: PlaybackState.playing,
      );
      addTearDown(status.dispose);

      await tester.pumpWidget(
        _wrap(status: status, path: '/library', child: const SizedBox.expand()),
      );

      final controller = _findController(tester);
      expect(controller.allowSnapshotting, isFalse);

      await tester.pump(const Duration(milliseconds: 499));
      expect(controller.allowSnapshotting, isFalse);

      await tester.pump(const Duration(milliseconds: 1));
      expect(controller.allowSnapshotting, isTrue);

      await tester.pumpWidget(const SizedBox());
    },
  );

  testWidgets(
    'disables snapshot immediately on pointer down and waits for release',
    (tester) async {
      final status = _TestPlaybackStatusProvider(
        initialState: PlaybackState.playing,
      );
      addTearDown(status.dispose);

      await tester.pumpWidget(
        _wrap(status: status, path: '/library', child: const SizedBox.expand()),
      );
      final controller = _findController(tester);

      await tester.pump(const Duration(milliseconds: 500));
      expect(controller.allowSnapshotting, isTrue);

      final gesture = await tester.startGesture(const Offset(100, 100));
      await tester.pump();
      expect(controller.allowSnapshotting, isFalse);

      // Stays live while pointer remains down past settle delay.
      await tester.pump(const Duration(milliseconds: 800));
      expect(controller.allowSnapshotting, isFalse);

      await gesture.up();
      await tester.pump(const Duration(milliseconds: 499));
      expect(controller.allowSnapshotting, isFalse);

      await tester.pump(const Duration(milliseconds: 1));
      expect(controller.allowSnapshotting, isTrue);
    },
  );

  testWidgets('disables snapshot immediately on pointer hover', (tester) async {
    final status = _TestPlaybackStatusProvider(
      initialState: PlaybackState.playing,
    );
    addTearDown(status.dispose);

    await tester.pumpWidget(
      _wrap(status: status, path: '/library', child: const SizedBox.expand()),
    );
    final controller = _findController(tester);

    await tester.pump(const Duration(milliseconds: 500));
    expect(controller.allowSnapshotting, isTrue);

    final mouse = await tester.createGesture(kind: PointerDeviceKind.mouse);
    await mouse.addPointer(location: const Offset(50, 50));
    await mouse.moveTo(const Offset(120, 80));
    await tester.pump();
    expect(controller.allowSnapshotting, isFalse);

    await tester.pump(const Duration(milliseconds: 500));
    expect(controller.allowSnapshotting, isTrue);
  });

  testWidgets('disables snapshot immediately on scroll notification', (
    tester,
  ) async {
    final status = _TestPlaybackStatusProvider(
      initialState: PlaybackState.playing,
    );
    addTearDown(status.dispose);

    await tester.pumpWidget(
      _wrap(
        status: status,
        path: '/library',
        child: ListView.builder(
          itemCount: 40,
          itemBuilder: (_, i) => SizedBox(height: 50, child: Text('Item $i')),
        ),
      ),
    );
    final controller = _findController(tester);

    await tester.pump(const Duration(milliseconds: 500));
    expect(controller.allowSnapshotting, isTrue);

    await tester.drag(find.byType(ListView), const Offset(0, -120));
    expect(controller.allowSnapshotting, isFalse);

    await tester.pump(const Duration(milliseconds: 500));
    expect(controller.allowSnapshotting, isTrue);
  });

  testWidgets(
    'disables snapshot immediately on route change, pause, and theme change',
    (tester) async {
      final status = _TestPlaybackStatusProvider(
        initialState: PlaybackState.playing,
      );
      addTearDown(status.dispose);

      await tester.pumpWidget(
        _wrap(status: status, path: '/library', child: const SizedBox.expand()),
      );
      final controller = _findController(tester);
      await tester.pump(const Duration(milliseconds: 500));
      expect(controller.allowSnapshotting, isTrue);

      // Route change to another eligible route resets settle timer.
      await tester.pumpWidget(
        _wrap(status: status, path: '/albums', child: const SizedBox.expand()),
      );
      expect(controller.allowSnapshotting, isFalse);
      await tester.pump(const Duration(milliseconds: 500));
      expect(controller.allowSnapshotting, isTrue);

      // Route change to excluded route stays disabled.
      await tester.pumpWidget(
        _wrap(status: status, path: '/lyrics', child: const SizedBox.expand()),
      );
      expect(controller.allowSnapshotting, isFalse);
      await tester.pump(const Duration(milliseconds: 500));
      expect(controller.allowSnapshotting, isFalse);

      // Back to eligible route re-arms snapshot after settle.
      await tester.pumpWidget(
        _wrap(status: status, path: '/artists', child: const SizedBox.expand()),
      );
      await tester.pump(const Duration(milliseconds: 500));
      expect(controller.allowSnapshotting, isTrue);

      // Playback pause disables immediately.
      status.setState(PlaybackState.paused);
      await tester.pump();
      expect(controller.allowSnapshotting, isFalse);

      // Resume re-arms after settle.
      status.setState(PlaybackState.playing);
      await tester.pump();
      expect(controller.allowSnapshotting, isFalse);
      await tester.pump(const Duration(milliseconds: 500));
      expect(controller.allowSnapshotting, isTrue);

      // Theme brightness change invalidates immediately and re-arms.
      await tester.pumpWidget(
        _wrap(
          status: status,
          path: '/artists',
          brightness: Brightness.dark,
          child: const SizedBox.expand(),
        ),
      );
      expect(controller.allowSnapshotting, isFalse);
      await tester.pump(const Duration(milliseconds: 500));
      expect(controller.allowSnapshotting, isTrue);
    },
  );

  testWidgets('ignores unrelated PlaybackStatusProvider notifications', (
    tester,
  ) async {
    final status = _TestPlaybackStatusProvider(
      initialState: PlaybackState.playing,
    );
    addTearDown(status.dispose);

    await tester.pumpWidget(
      _wrap(status: status, path: '/library', child: const SizedBox.expand()),
    );
    final controller = _findController(tester);
    await tester.pump(const Duration(milliseconds: 500));
    expect(controller.allowSnapshotting, isTrue);

    status.updateTitle('Next Song');
    await tester.pump();
    expect(controller.allowSnapshotting, isTrue);
  });

  testWidgets(
    'ignoreRouteAllowlist snapshots on excluded routes and invalidates on '
    'invalidationKey changes',
    (tester) async {
      final status = _TestPlaybackStatusProvider(
        initialState: PlaybackState.playing,
      );
      addTearDown(status.dispose);

      Widget buildWithKey(Object? key) =>
          ChangeNotifierProvider<PlaybackStatusProvider>.value(
            value: status,
            child: FluentTheme(
              data: FluentThemeData(brightness: Brightness.light),
              child: Directionality(
                textDirection: TextDirection.ltr,
                child: StaticContentSnapshot(
                  path: '/lyrics',
                  ignoreRouteAllowlist: true,
                  invalidationKey: key,
                  child: const SizedBox.expand(),
                ),
              ),
            ),
          );

      await tester.pumpWidget(buildWithKey('track-1'));
      final controller = _findController(tester);
      expect(controller.allowSnapshotting, isFalse);

      await tester.pump(const Duration(milliseconds: 500));
      expect(controller.allowSnapshotting, isTrue);

      // Same invalidationKey keeps snapshot active.
      await tester.pumpWidget(buildWithKey('track-1'));
      expect(controller.allowSnapshotting, isTrue);

      // Changing invalidationKey immediately un-snapshots and restarts timer.
      await tester.pumpWidget(buildWithKey('track-2'));
      expect(controller.allowSnapshotting, isFalse);

      await tester.pump(const Duration(milliseconds: 499));
      expect(controller.allowSnapshotting, isFalse);

      await tester.pump(const Duration(milliseconds: 1));
      expect(controller.allowSnapshotting, isTrue);
    },
  );

  testWidgets('snapshots library detail routes after 500ms settle delay', (
    tester,
  ) async {
    final status = _TestPlaybackStatusProvider(
      initialState: PlaybackState.playing,
    );
    addTearDown(status.dispose);

    const detailRoutes = [
      '/artists/detail',
      '/artists/section',
      '/artists/albums',
      '/albums/detail',
      '/genres/detail',
      '/playlists/detail',
    ];

    for (final route in detailRoutes) {
      await tester.pumpWidget(
        _wrap(status: status, path: route, child: const SizedBox.expand()),
      );
      final controller = _findController(tester);
      expect(
        controller.allowSnapshotting,
        isFalse,
        reason: 'route $route must wait for settle delay',
      );
      await tester.pump(const Duration(milliseconds: 500));
      expect(
        controller.allowSnapshotting,
        isTrue,
        reason: 'route $route must snapshot once settled',
      );
    }
  });

  testWidgets(
    'stays live during active scroll and resets scrolling state on route change',
    (tester) async {
      final status = _TestPlaybackStatusProvider(
        initialState: PlaybackState.playing,
      );
      addTearDown(status.dispose);

      await tester.pumpWidget(
        _wrap(
          status: status,
          path: '/tracks',
          child: ListView.builder(
            itemCount: 40,
            itemBuilder: (_, i) => SizedBox(height: 50, child: Text('Track $i')),
          ),
        ),
      );
      final controller = _findController(tester);
      await tester.pump(const Duration(milliseconds: 500));
      expect(controller.allowSnapshotting, isTrue);

      final gesture = await tester.startGesture(const Offset(100, 300));
      await gesture.moveBy(const Offset(0, -100));
      await tester.pump();
      await gesture.up();
      await tester.pump();
      expect(controller.allowSnapshotting, isFalse);

      // Route change mid-scroll must clear scrolling state so the new route
      // can snapshot after the normal settle delay.
      await tester.pumpWidget(
        _wrap(status: status, path: '/library', child: const SizedBox.expand()),
      );
      expect(controller.allowSnapshotting, isFalse);
      await tester.pump(const Duration(milliseconds: 500));
      expect(controller.allowSnapshotting, isTrue);
    },
  );

  testWidgets('disposes internal controller and pending timer cleanly', (
    tester,
  ) async {
    final status = _TestPlaybackStatusProvider(
      initialState: PlaybackState.playing,
    );
    addTearDown(status.dispose);

    await tester.pumpWidget(
      _wrap(status: status, path: '/library', child: const SizedBox.expand()),
    );
    final controller = _findController(tester);

    // Unmount while the 500ms settle timer is still pending.
    await tester.pumpWidget(const SizedBox());

    // Internal controller must be disposed (notify/listener throws in debug).
    expect(
      () => controller.addListener(() {}),
      throwsA(isA<FlutterError>()),
    );
    // Advancing past the old settle delay must not trigger any timer errors.
    await tester.pump(const Duration(milliseconds: 600));
  });
}
