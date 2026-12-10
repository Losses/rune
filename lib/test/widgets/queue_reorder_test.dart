import 'dart:async';

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/gestures.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';

import '../../bindings/bindings.dart';
import '../../l10n/app_localizations.dart';
import '../../providers/playlist.dart';
import '../../providers/request_capabilities.dart';
import '../../providers/status.dart';
import '../../widgets/playback_controller/queue.dart';

void main() {
  late List<MethodCall> hapticCalls;

  setUp(() {
    hapticCalls = <MethodCall>[];
    TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
        .setMockMethodCallHandler(SystemChannels.platform, (call) async {
          if (call.method == 'HapticFeedback.vibrate') {
            hapticCalls.add(call);
          }
          return null;
        });
  });

  tearDown(() {
    TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
        .setMockMethodCallHandler(SystemChannels.platform, null);
  });

  Future<PlaylistProvider> pumpQueue(
    WidgetTester tester, {
    int count = 5,
    required List<MovePlaylistItemRequest> moves,
  }) async {
    tester.view.devicePixelRatio = 1;
    tester.view.physicalSize = const Size(400, 500);
    addTearDown(tester.view.reset);

    final updates = StreamController<PlaylistUpdate>();
    final failures = StreamController<RequestFailedResponse>();
    final playlist = PlaylistProvider(
      playlistUpdates: updates.stream,
      requestFailures: failures.stream,
      sendMoveRequest: moves.add,
    );
    final status = PlaybackStatusProvider();
    addTearDown(() async {
      await tester.pumpWidget(const SizedBox());
      playlist.dispose();
      status.dispose();
      await updates.close();
      await failures.close();
    });

    updates.add(
      PlaylistUpdate(
        items: [
          for (var i = 0; i < count; i++)
            PlaylistItem(
              item: PlayingItemRefIndependentFile(path: 'p$i'),
              artist: 'Artist',
              album: 'Album',
              title: 'Track $i',
              duration: 60,
            ),
        ],
        sessionId: 'session',
        revision: Uint64.fromBigInt(BigInt.from(1)),
      ),
    );
    await tester.pump();

    await tester.pumpWidget(
      MultiProvider(
        providers: [
          ChangeNotifierProvider<PlaylistProvider>.value(value: playlist),
          ChangeNotifierProvider(create: (_) => RequestCapabilitiesProvider()),
          ChangeNotifierProvider<PlaybackStatusProvider>.value(value: status),
        ],
        child: const FluentApp(
          locale: Locale('en'),
          localizationsDelegates: AppLocalizations.localizationsDelegates,
          supportedLocales: AppLocalizations.supportedLocales,
          home: ScaffoldPage(content: SizedBox.expand(child: Queue())),
        ),
      ),
    );
    await tester.pumpAndSettle();
    return playlist;
  }

  Future<void> dragSmoothly(
    WidgetTester tester,
    TestGesture gesture,
    Offset totalDelta, {
    int steps = 12,
    Duration stepDuration = const Duration(milliseconds: 25),
  }) async {
    final stepDelta = Offset(totalDelta.dx / steps, totalDelta.dy / steps);
    for (var i = 0; i < steps; i++) {
      await gesture.moveBy(stepDelta);
      await tester.pump(stepDuration);
    }
  }

  testWidgets(
    'mouse drag reorders queue downward and upward with exact indices and no haptics',
    (tester) async {
      final moves = <MovePlaylistItemRequest>[];
      final playlist = await pumpQueue(tester, count: 4, moves: moves);

      final row0 = tester.getCenter(find.text('Track 0'));
      final row2 = tester.getCenter(find.text('Track 2'));

      // Drag Track 0 downward past Track 2 -> [Track 1, Track 2, Track 0, Track 3].
      final downGesture = await tester.startGesture(
        row0,
        kind: PointerDeviceKind.mouse,
      );
      await dragSmoothly(tester, downGesture, Offset(0, row2.dy - row0.dy + 8));
      await downGesture.up();
      await tester.pumpAndSettle();

      expect(tester.takeException(), isNull);
      expect(hapticCalls, isEmpty);
      expect(moves, hasLength(1));
      expect(moves.last.oldIndex, 0);
      expect(moves.last.newIndex, 2);
      expect(
        playlist.items.map((e) => e.entry.title).toList(),
        ['Track 1', 'Track 2', 'Track 0', 'Track 3'],
      );

      // Drag Track 3 upward to index 0 -> [Track 3, Track 1, Track 2, Track 0].
      final topCenter = tester.getCenter(find.text('Track 1'));
      final bottomCenter = tester.getCenter(find.text('Track 3'));
      final upGesture = await tester.startGesture(
        bottomCenter,
        kind: PointerDeviceKind.mouse,
      );
      await dragSmoothly(
        tester,
        upGesture,
        Offset(0, topCenter.dy - bottomCenter.dy - 8),
      );
      await upGesture.up();
      await tester.pumpAndSettle();

      expect(tester.takeException(), isNull);
      expect(hapticCalls, isEmpty);
      expect(moves, hasLength(2));
      expect(moves.last.oldIndex, 3);
      expect(moves.last.newIndex, 0);
      expect(
        playlist.items.map((e) => e.entry.title).toList(),
        ['Track 3', 'Track 1', 'Track 2', 'Track 0'],
      );
    },
  );

  testWidgets(
    'touch pointer ignores immediate drag and requires long press with haptic on drag start',
    (tester) async {
      final moves = <MovePlaylistItemRequest>[];
      final playlist = await pumpQueue(tester, count: 4, moves: moves);

      final row0 = tester.getCenter(find.text('Track 0'));
      final row2 = tester.getCenter(find.text('Track 2'));

      // Immediate touch drag must not reorder or trigger haptics.
      final immediate = await tester.startGesture(
        row0,
        kind: PointerDeviceKind.touch,
      );
      await immediate.moveBy(Offset(0, row2.dy - row0.dy + 8));
      await tester.pump();
      await immediate.up();
      await tester.pumpAndSettle();

      expect(moves, isEmpty);
      expect(hapticCalls, isEmpty);
      expect(
        playlist.items.map((e) => e.entry.title).toList(),
        ['Track 0', 'Track 1', 'Track 2', 'Track 3'],
      );

      // Long-pressing with touch fires selectionClick once and allows reorder.
      final longPress = await tester.startGesture(
        row0,
        kind: PointerDeviceKind.touch,
      );
      await tester.pump(const Duration(milliseconds: 100));
      expect(hapticCalls, isEmpty);

      await tester.pump(kLongPressTimeout);
      expect(hapticCalls, hasLength(1));
      expect(hapticCalls.single.arguments, 'HapticFeedbackType.selectionClick');

      await dragSmoothly(tester, longPress, Offset(0, row2.dy - row0.dy + 8));
      await longPress.up();
      await tester.pumpAndSettle();

      expect(tester.takeException(), isNull);
      expect(hapticCalls, hasLength(1));
      expect(moves, hasLength(1));
      expect(moves.last.oldIndex, 0);
      expect(moves.last.newIndex, 2);
      expect(
        playlist.items.map((e) => e.entry.title).toList(),
        ['Track 1', 'Track 2', 'Track 0', 'Track 3'],
      );
    },
    variant: TargetPlatformVariant.only(TargetPlatform.linux),
  );
}
