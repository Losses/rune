import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter_test/flutter_test.dart';

import '../../utils/dialogs/unavailable_dialog_on_band.dart';
import '../../widgets/title_bar/modal_route_observer.dart';
import '../../widgets/title_bar/modal_window_drag_layer.dart';

class _Counter extends StatefulWidget {
  const _Counter();

  @override
  State<_Counter> createState() => _CounterState();
}

class _CounterState extends State<_Counter> {
  static int created = 0;

  @override
  void initState() {
    super.initState();
    created++;
  }

  @override
  Widget build(BuildContext context) => const SizedBox.expand();
}

class _Harness {
  final observer = ModalRouteObserver();
  final navKey = GlobalKey<NavigatorState>();
  int drags = 0;
  int pageTaps = 0;
  int dialogTaps = 0;
  int ancestorMoves = 0;

  Widget build({
    TargetPlatform platform = TargetPlatform.macOS,
    bool linuxCustom = false,
  }) {
    return FluentApp(
      navigatorKey: navKey,
      navigatorObservers: [observer],
      builder: (context, child) => Listener(
        onPointerMove: (_) => ancestorMoves++,
        child: ModalWindowDragLayer(
          hasOpenPopup: observer.hasOpenPopup,
          targetPlatform: platform,
          linuxCustomWindowControls: linuxCustom,
          onStartDragging: () => drags++,
          child: child!,
        ),
      ),
      home: Stack(
        children: [
          const _Counter(),
          Positioned(
            top: 5,
            left: 600,
            child: GestureDetector(
              onTap: () => pageTaps++,
              child: const SizedBox(width: 100, height: 20),
            ),
          ),
          Positioned(
            top: 200,
            left: 100,
            child: GestureDetector(
              onTap: () => pageTaps++,
              child: const SizedBox(width: 100, height: 50),
            ),
          ),
        ],
      ),
    );
  }

  Future<void> drag(WidgetTester t, double y, {double dx = 30}) async {
    final g = await t.startGesture(Offset(400, y));
    await g.moveBy(Offset(dx, 0));
    await g.up();
    await t.pump();
  }

  Future<void> open(
    WidgetTester t, {
    bool dismissible = true,
    Widget? content,
  }) async {
    showDialog<void>(
      context: navKey.currentContext!,
      barrierDismissible: dismissible,
      builder: (_) =>
          content ?? const Center(child: SizedBox(width: 10, height: 10)),
    );
    await t.pumpAndSettle();
  }
}

void main() {
  testWidgets('inert when no modal is open', (t) async {
    final h = _Harness();
    addTearDown(h.observer.dispose);
    await t.pumpWidget(h.build());
    await h.drag(t, 10);
    expect(h.drags, 0);
  });

  testWidgets('opening and closing a modal keeps child mounted', (t) async {
    final h = _Harness();
    addTearDown(h.observer.dispose);
    _CounterState.created = 0;
    await t.pumpWidget(h.build());
    await h.open(t);
    h.navKey.currentState!.pop();
    await t.pumpAndSettle();
    expect(_CounterState.created, 1);
  });

  testWidgets('macOS strip is 40px', (t) async {
    final h = _Harness();
    addTearDown(h.observer.dispose);
    await t.pumpWidget(h.build());
    await h.open(t);
    await h.drag(t, 20);
    expect(h.drags, greaterThan(0));
    final n = h.drags;
    expect(h.observer.hasOpenPopup.value, isTrue);
    await h.drag(t, 60);
    expect(h.drags, n);
  });

  testWidgets('windows strip is 30px', (t) async {
    final h = _Harness();
    addTearDown(h.observer.dispose);
    await t.pumpWidget(h.build(platform: TargetPlatform.windows));
    await h.open(t);
    await h.drag(t, 20);
    expect(h.drags, greaterThan(0));
    final n = h.drags;
    expect(h.observer.hasOpenPopup.value, isTrue);
    await h.drag(t, 50);
    expect(h.drags, n);
  });

  testWidgets('linux custom frame is 30px, off is inactive', (t) async {
    final h = _Harness();
    addTearDown(h.observer.dispose);
    await t.pumpWidget(
      h.build(platform: TargetPlatform.linux, linuxCustom: true),
    );
    await h.open(t);
    await h.drag(t, 20);
    expect(h.drags, greaterThan(0));
    final n = h.drags;
    expect(h.observer.hasOpenPopup.value, isTrue);
    await h.drag(t, 50);
    expect(h.drags, n);

    final off = _Harness();
    addTearDown(off.observer.dispose);
    await t.pumpWidget(off.build(platform: TargetPlatform.linux));
    await off.open(t);
    await off.drag(t, 20);
    expect(off.drags, 0);
  });

  for (final p in [TargetPlatform.android, TargetPlatform.iOS]) {
    testWidgets('$p is inactive', (t) async {
      final h = _Harness();
      addTearDown(h.observer.dispose);
      await t.pumpWidget(h.build(platform: p));
      await h.open(t);
      await h.drag(t, 10);
      expect(h.drags, 0);
    });
  }

  testWidgets('barrier blocks the page below', (t) async {
    final h = _Harness();
    addTearDown(h.observer.dispose);
    await t.pumpWidget(h.build());
    await h.open(t, dismissible: false);
    await t.tapAt(const Offset(150, 225));
    await t.pumpAndSettle();
    expect(h.pageTaps, 0);
  });

  testWidgets('barrier tap dismisses only when dismissible', (t) async {
    final h = _Harness();
    addTearDown(h.observer.dispose);
    await t.pumpWidget(h.build());
    await h.open(t, dismissible: false);
    await t.tapAt(const Offset(700, 500));
    await t.pumpAndSettle();
    expect(h.observer.hasOpenPopup.value, isTrue);

    h.navKey.currentState!.pop();
    await t.pumpAndSettle();
    await h.open(t);
    await t.tapAt(const Offset(700, 500));
    await t.pumpAndSettle();
    expect(h.observer.hasOpenPopup.value, isFalse);
  });

  testWidgets('ancestor Listener still sees moves with no modal', (t) async {
    final h = _Harness();
    addTearDown(h.observer.dispose);
    await t.pumpWidget(h.build());
    await h.drag(t, 300);
    expect(h.ancestorMoves, greaterThan(0));
    await h.drag(t, 20);
    expect(h.ancestorMoves, greaterThan(1));
  });

  testWidgets('tap in strip follows barrierDismissible, never drags', (
    t,
  ) async {
    for (final dismissible in [true, false]) {
      final h = _Harness();
      addTearDown(h.observer.dispose);
      await t.pumpWidget(h.build());
      await h.open(t, dismissible: dismissible);
      await t.tapAt(const Offset(400, 20));
      await t.pumpAndSettle();
      expect(h.observer.hasOpenPopup.value, !dismissible);
      expect(h.drags, 0);
      await t.pumpWidget(const SizedBox());
    }
  });

  testWidgets('page button under the strip is blocked', (t) async {
    final h = _Harness();
    addTearDown(h.observer.dispose);
    await t.pumpWidget(h.build());
    await h.open(t, dismissible: false);
    await t.tapAt(const Offset(650, 15));
    await t.pumpAndSettle();
    expect(h.pageTaps, 0);
  });

  testWidgets('dialog control overlapping the strip is protected', (t) async {
    final h = _Harness();
    addTearDown(h.observer.dispose);
    await t.pumpWidget(h.build());
    await h.open(
      t,
      dismissible: false,
      content: Align(
        alignment: Alignment.topCenter,
        child: GestureDetector(
          behavior: HitTestBehavior.opaque,
          onTap: () => h.dialogTaps++,
          child: const SizedBox(width: 100, height: 30, key: Key('btn')),
        ),
      ),
    );
    final c = t.getCenter(find.byKey(const Key('btn')));
    await t.tapAt(c);
    expect(h.dialogTaps, 1);
    final g = await t.startGesture(c);
    await g.moveBy(const Offset(2, 0));
    await g.moveBy(const Offset(10, 0));
    await g.up();
    await t.pump();
    expect(h.drags, 0);
  });

  testWidgets('ScrollableDialogFrame backdrop drags only inside the strip', (
    t,
  ) async {
    final h = _Harness();
    addTearDown(h.observer.dispose);
    await t.pumpWidget(h.build());
    await h.open(
      t,
      dismissible: false,
      content: const ScrollableDialogFrame(
        child: Center(child: SizedBox(width: 100, height: 50)),
      ),
    );
    await h.drag(t, 20);
    expect(h.drags, 1);
    await h.drag(t, 60);
    expect(h.drags, 1);
  });

  testWidgets('control overlapping the strip in ScrollableDialogFrame', (
    t,
  ) async {
    final h = _Harness();
    addTearDown(h.observer.dispose);
    await t.pumpWidget(h.build());
    await h.open(
      t,
      dismissible: false,
      content: ScrollableDialogFrame(
        child: Align(
          alignment: Alignment.topCenter,
          child: GestureDetector(
            behavior: HitTestBehavior.opaque,
            onTap: () => h.dialogTaps++,
            child: const SizedBox(width: 100, height: 30, key: Key('btn')),
          ),
        ),
      ),
    );
    final c = t.getCenter(find.byKey(const Key('btn')));
    await t.tapAt(c);
    expect(h.dialogTaps, 1);
    final g = await t.startGesture(c);
    await g.moveBy(const Offset(2, 0));
    await g.moveBy(const Offset(10, 0));
    await g.up();
    await t.pump();
    expect(h.drags, 0);
  });

  testWidgets('inert after the last modal pops', (t) async {
    final h = _Harness();
    addTearDown(h.observer.dispose);
    await t.pumpWidget(h.build());
    await h.open(t);
    h.navKey.currentState!.pop();
    await t.pumpAndSettle();
    await h.drag(t, 20);
    expect(h.drags, 0);
  });

  group('observer', () {
    PopupRoute<void> popup() =>
        RawDialogRoute<void>(pageBuilder: (_, _, _) => const SizedBox());

    testWidgets('nested modals', (t) async {
      final h = _Harness();
      addTearDown(h.observer.dispose);
      await t.pumpWidget(h.build());
      final nav = h.navKey.currentState!;
      nav.push(popup());
      nav.push(popup());
      await t.pumpAndSettle();
      nav.pop();
      await t.pumpAndSettle();
      expect(h.observer.hasOpenPopup.value, isTrue);
      nav.pop();
      await t.pumpAndSettle();
      expect(h.observer.hasOpenPopup.value, isFalse);
    });

    testWidgets('removeRoute', (t) async {
      final h = _Harness();
      addTearDown(h.observer.dispose);
      await t.pumpWidget(h.build());
      final nav = h.navKey.currentState!;
      final r = popup();
      nav.push(r);
      await t.pumpAndSettle();
      expect(h.observer.hasOpenPopup.value, isTrue);
      nav.removeRoute(r);
      await t.pumpAndSettle();
      expect(h.observer.hasOpenPopup.value, isFalse);
    });

    testWidgets('replace popup with popup and with page', (t) async {
      final h = _Harness();
      addTearDown(h.observer.dispose);
      await t.pumpWidget(h.build());
      final nav = h.navKey.currentState!;
      nav.push(popup());
      await t.pumpAndSettle();
      nav.pushReplacement(popup());
      await t.pumpAndSettle();
      expect(h.observer.hasOpenPopup.value, isTrue);
      nav.pushReplacement(
        PageRouteBuilder<void>(pageBuilder: (_, _, _) => const SizedBox()),
      );
      await t.pumpAndSettle();
      expect(h.observer.hasOpenPopup.value, isFalse);
    });
  });
}
