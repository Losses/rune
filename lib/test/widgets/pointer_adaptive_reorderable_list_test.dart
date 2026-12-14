import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/gestures.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';

import '../../providers/playback_controller.dart';
import '../../utils/settings_manager.dart';
import '../../widgets/pointer_adaptive_reorderable_list.dart';

class _TestHarness extends StatefulWidget {
  const _TestHarness({required this.initialItems});

  final List<String> initialItems;

  @override
  State<_TestHarness> createState() => _TestHarnessState();
}

class _TestHarnessState extends State<_TestHarness> {
  late final List<String> _items = List<String>.of(widget.initialItems);

  List<String> get items => List<String>.unmodifiable(_items);

  void _onReorder(int oldIndex, int newIndex) {
    setState(() {
      final moved = _items.removeAt(oldIndex);
      _items.insert(newIndex, moved);
    });
  }

  @override
  Widget build(BuildContext context) {
    return FluentApp(
      home: ScaffoldPage(
        content: SingleChildScrollView(
          child: PointerAdaptiveReorderableList(
            onReorder: _onReorder,
            children: [
              for (final item in _items)
                SizedBox(
                  key: ValueKey(item),
                  height: 60,
                  width: double.infinity,
                  child: Align(
                    alignment: Alignment.centerLeft,
                    child: Text(item),
                  ),
                ),
            ],
          ),
        ),
      ),
    );
  }
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  SettingsManager.useInMemoryForTesting();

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

  testWidgets('mouse pointer starts dragging immediately without haptics', (
    tester,
  ) async {
    await tester.pumpWidget(
      const _TestHarness(initialItems: ['A', 'B', 'C', 'D']),
    );
    final state = tester.state<_TestHarnessState>(find.byType(_TestHarness));

    final start = tester.getCenter(find.text('A'));
    final gesture = await tester.startGesture(
      start,
      kind: PointerDeviceKind.mouse,
    );
    // Move immediately without waiting for long-press timeout.
    await dragSmoothly(tester, gesture, const Offset(0, 120));
    await gesture.up();
    await tester.pumpAndSettle();

    expect(state.items, ['B', 'C', 'A', 'D']);
    expect(hapticCalls, isEmpty);
  });

  testWidgets(
    'touch pointer ignores immediate drag and requires long press with haptic on drag start',
    (tester) async {
      await tester.pumpWidget(
        const _TestHarness(initialItems: ['A', 'B', 'C', 'D']),
      );
      final state = tester.state<_TestHarnessState>(find.byType(_TestHarness));

      // Immediate touch drag without holding must NOT reorder or trigger haptics.
      final immediateStart = tester.getCenter(find.text('A'));
      final immediateGesture = await tester.startGesture(
        immediateStart,
        kind: PointerDeviceKind.touch,
      );
      await immediateGesture.moveBy(const Offset(0, 120));
      await tester.pump();
      await immediateGesture.up();
      await tester.pumpAndSettle();

      expect(state.items, ['A', 'B', 'C', 'D']);
      expect(hapticCalls, isEmpty);

      // Long-pressing with touch must trigger haptic once when the drag starts,
      // then allow reordering downward.
      final longPressStart = tester.getCenter(find.text('A'));
      final longPressGesture = await tester.startGesture(
        longPressStart,
        kind: PointerDeviceKind.touch,
      );
      // Before the long-press timeout elapses, no haptic has fired yet.
      await tester.pump(const Duration(milliseconds: 100));
      expect(hapticCalls, isEmpty);

      // Advance past the long-press threshold to start the drag.
      await tester.pump(kLongPressTimeout);
      expect(hapticCalls, hasLength(1));
      expect(hapticCalls.single.arguments, 'HapticFeedbackType.selectionClick');

      await dragSmoothly(tester, longPressGesture, const Offset(0, 120));
      await longPressGesture.up();
      await tester.pumpAndSettle();

      expect(state.items, ['B', 'C', 'A', 'D']);
      expect(hapticCalls, hasLength(1));
    },
  );

  testWidgets('reorders accurately both downward and upward', (tester) async {
    await tester.pumpWidget(
      const _TestHarness(initialItems: ['A', 'B', 'C', 'D']),
    );
    final state = tester.state<_TestHarnessState>(find.byType(_TestHarness));

    // Downward: move index 0 ('A') down past index 1 ('B') -> ['B', 'A', 'C', 'D'].
    final downGesture = await tester.startGesture(
      tester.getCenter(find.text('A')),
      kind: PointerDeviceKind.mouse,
    );
    await dragSmoothly(tester, downGesture, const Offset(0, 60));
    await downGesture.up();
    await tester.pumpAndSettle();
    expect(state.items, ['B', 'A', 'C', 'D']);

    // Upward: move index 3 ('D') up to index 0 -> ['D', 'B', 'A', 'C'].
    final upGesture = await tester.startGesture(
      tester.getCenter(find.text('D')),
      kind: PointerDeviceKind.mouse,
    );
    await dragSmoothly(tester, upGesture, const Offset(0, -180));
    await upGesture.up();
    await tester.pumpAndSettle();
    expect(state.items, ['D', 'B', 'A', 'C']);
  });

  testWidgets('rapid repeated back-and-forth dragging does not freeze or throw', (
    tester,
  ) async {
    await tester.pumpWidget(
      const _TestHarness(initialItems: ['A', 'B', 'C', 'D']),
    );
    final state = tester.state<_TestHarnessState>(find.byType(_TestHarness));

    // Oscillate one dragged item rapidly back and forth across the list.
    final gesture = await tester.startGesture(
      tester.getCenter(find.text('A')),
      kind: PointerDeviceKind.mouse,
    );
    for (var cycle = 0; cycle < 15; cycle++) {
      await gesture.moveBy(const Offset(0, 200));
      await tester.pump(const Duration(milliseconds: 16));
      await gesture.moveBy(const Offset(0, -200));
      await tester.pump(const Duration(milliseconds: 16));
    }
    await dragSmoothly(tester, gesture, const Offset(0, 200));
    await gesture.up();
    await tester.pumpAndSettle();

    expect(state.items, ['B', 'C', 'D', 'A']);
    expect(tester.takeException(), isNull);

    // Follow immediately with multiple rapid separate drags.
    for (var i = 0; i < 6; i++) {
      final first = state.items.first;
      final quick = await tester.startGesture(
        tester.getCenter(find.text(first)),
        kind: PointerDeviceKind.mouse,
      );
      await quick.moveBy(const Offset(0, 120));
      await tester.pump(const Duration(milliseconds: 16));
      await quick.up();
      await tester.pump(const Duration(milliseconds: 16));
    }
    await tester.pumpAndSettle();

    expect(state.items.toSet(), {'A', 'B', 'C', 'D'});
    expect(tester.takeException(), isNull);
  });

  test('PlaybackControllerProvider.reorderShown validates bounds and order', () {
    final provider = PlaybackControllerProvider();
    addTearDown(provider.dispose);
    final initial = provider.entries.map((e) => e.id).toList();
    expect(initial.length, greaterThanOrEqualTo(3));

    // Out-of-bounds indices are ignored safely.
    provider.reorderShown(provider.entries, -1, 1);
    provider.reorderShown(provider.entries, 0, provider.entries.length);
    provider.reorderShown(provider.entries, 1, 1);
    expect(provider.entries.map((e) => e.id).toList(), initial);

    // Move first item to index 2, then back to index 0.
    provider.reorderShown(provider.entries, 0, 2);
    expect(provider.entries[2].id, initial[0]);
    provider.reorderShown(provider.entries, 2, 0);
    expect(provider.entries.map((e) => e.id).toList(), initial);
  });
}
