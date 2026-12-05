import 'dart:ui' as ui;

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter_test/flutter_test.dart';

import '../../widgets/router/no_effect_page_route.dart';
import '../../widgets/tile/fast_flip_cover_grid.dart';
import '../../widgets/tile/utils/image_memory_manager.dart';
import '../../widgets/tile/utils/image_proxy.dart';

class _ServingProxy extends ImageProxy {
  _ServingProxy(this.image) : super(manager: ImageMemoryManager());
  final ui.Image image;
  @override
  ui.Image? getCachedImage(String path, int size) => null;
  @override
  Future<ui.Image> requestImage(String path, int size) => Future.value(image);
  @override
  void dispose() {}
}

Future<ui.Image> _image() async {
  final recorder = ui.PictureRecorder();
  Canvas(
    recorder,
  ).drawRect(const Rect.fromLTWH(0, 0, 2, 2), Paint()..color = Colors.red);
  return recorder.endRecording().toImage(2, 2);
}

/// The refreshes in [seconds] seconds that something asked a frame for.
Future<int> _askedFor(WidgetTester tester, int seconds) async {
  var asked = 0;
  for (var i = 0; i < seconds * 60; i++) {
    await tester.binding.delayed(const Duration(microseconds: 16667));
    if (tester.binding.hasScheduledFrame) asked++;
    await tester.pump();
  }
  return asked;
}

void main() {
  // The cover wall, and the visualizer in it, opens as a page over a library
  // page whose cards turn their covers every 8 s. Under the wall a card
  // turned them all the same: on a Radxa ZERO 3, half a second of frames at
  // 60 fps every 8 s that drew nothing, and a scene frame lost to them.
  testWidgets('a card under another page turns no covers and asks for no '
      'frames; back on top it turns them again', (tester) async {
    final image = (await tester.runAsync(_image))!;
    final navigator = GlobalKey<NavigatorState>();
    await tester.pumpWidget(
      FluentApp(
        navigatorKey: navigator,
        home: Center(
          child: SizedBox(
            width: 90,
            height: 90,
            child: FastFlipCoverGrid(
              paths: [for (var i = 0; i < 12; i++) 'cover$i'],
              size: 90,
              name: 'card',
              colors: [Colors.red],
              imageProxy: _ServingProxy(image),
            ),
          ),
        ),
      ),
    );
    await tester.pumpAndSettle();

    // On top, the card turns covers within 16 s.
    expect(await _askedFor(tester, 16), greaterThan(0));
    await tester.pumpAndSettle();

    navigator.currentState!.push(
      NoEffectPageRoute<void>(builder: (_) => const SizedBox.expand()),
    );
    await tester.pumpAndSettle();
    expect(await _askedFor(tester, 24), 0);

    navigator.currentState!.pop();
    await tester.pumpAndSettle();
    expect(await _askedFor(tester, 16), greaterThan(0));
    await tester.pumpAndSettle();
  });
}
