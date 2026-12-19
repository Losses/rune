import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'package:rune/providers/playback_controller.dart';
import 'package:rune/utils/platform.dart';
import 'package:rune/utils/visualizer_supported.dart';
import 'package:rune/widgets/playback_controller/constants/controller_items.dart';

void main() {
  tearDown(() => debugIsTvOS = null);

  testWidgets('full screen is not on offer on a television, which the app '
      'always fills', (tester) async {
    await tester.pumpWidget(const SizedBox());
    final context = tester.element(find.byType(SizedBox));
    final fullScreen = controllerItems.firstWhere(
      (item) => item.id == 'fullscreen',
    );
    expect(fullScreen.isAvailable(context), isTrue);

    debugIsTvOS = true;
    expect(fullScreen.isAvailable(context), isFalse);
  });

  testWidgets('the visualizer lab, which is worked with a pointer, is not on '
      'offer with a remote', (tester) async {
    addTearDown(() => debugTvOSVisualizerDefine = null);
    await tester.pumpWidget(const SizedBox());
    final context = tester.element(find.byType(SizedBox));
    final lab = controllerItems.firstWhere(
      (item) => item.id == 'visualizer_lab',
    );

    debugIsTvOS = true;
    debugTvOSVisualizerDefine = true;
    expect(lab.isAvailable(context), isFalse);
  });

  test('Play on is visible by default immediately after playlist', () {
    final ids = [for (final item in controllerItems) item.id];
    expect(ids[ids.indexOf('playlist') + 1], 'play_on');
    expect(ids.indexOf('play_on'), lessThan(ids.indexOf('hidden')));
  });

  test('an entry the saved order lacks goes to the end, past the hidden', () {
    final ids = [for (final item in controllerItems) item.id];
    final added = ids.last;
    // An order saved before the last entry came: the first two swapped.
    final saved = [ids[1], ids[0], ...ids.sublist(2, ids.length - 1)];
    final ordered = [
      for (final entry in orderControllerEntries(controllerItems, saved))
        entry.id,
    ];
    expect(ordered.sublist(0, saved.length), saved);
    expect(ordered.last, added);
    expect(ordered.indexOf(added), greaterThan(ordered.indexOf('hidden')));
  });

  test('entries the saved order lacks keep their own order', () {
    final ids = [for (final item in controllerItems) item.id];
    final ordered = [
      for (final entry in orderControllerEntries(controllerItems, [ids.last]))
        entry.id,
    ];
    expect(ordered, [ids.last, ...ids.sublist(0, ids.length - 1)]);
  });
}
