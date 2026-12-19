import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_symbols_icons/symbols.dart';

import '../../bindings/bindings.dart';
import '../../providers/visualizer_scenes.dart';
import '../../screens/cover_wall/widgets/cover_wall_keys.dart';
import '../../screens/cover_wall/widgets/scene_menu_button.dart';
import '../../utils/platform.dart';
import '../../widgets/directional_input/directional_input_scope.dart';

void main() {
  tearDown(() => debugIsTvOS = null);

  late int nexts;
  late int previouses;
  late int randoms;
  late FocusNode left;
  late FocusNode right;

  setUp(() {
    nexts = 0;
    previouses = 0;
    randoms = 0;
    left = FocusNode(debugLabel: 'left');
    right = FocusNode(debugLabel: 'right');
    addTearDown(left.dispose);
    addTearDown(right.dispose);
  });

  Widget page({required bool showVisualizer}) => FluentApp(
    builder: (context, child) => DirectionalInputScope(child: child!),
    home: CoverWallKeys(
      showVisualizer: showVisualizer,
      onNext: () => nexts++,
      onPrevious: () => previouses++,
      onRandom: () => randoms++,
      child: Row(
        children: [
          Button(focusNode: left, onPressed: () {}, child: const Text('Left')),
          const ColoredBox(
            color: Color(0xFF000000),
            child: SizedBox(width: 200, height: 200),
          ),
          Button(
            focusNode: right,
            onPressed: () {},
            child: const Text('Right'),
          ),
        ],
      ),
    ),
  );

  group('without a remote', () {
    testWidgets('the page holds the focus while the visualizer shows, and '
        'right, left and R change the scene', (tester) async {
      await tester.pumpWidget(page(showVisualizer: true));
      await tester.pump();
      final focus = FocusManager.instance.primaryFocus;
      expect(focus, isNotNull);
      expect(identical(focus, left) || identical(focus, right), isFalse);

      await tester.sendKeyEvent(LogicalKeyboardKey.arrowRight);
      expect((nexts, previouses, randoms), (1, 0, 0));
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowLeft);
      expect((nexts, previouses, randoms), (1, 1, 0));
      await tester.sendKeyEvent(LogicalKeyboardKey.keyR);
      expect((nexts, previouses, randoms), (1, 1, 1));
      expect(FocusManager.instance.primaryFocus, same(focus));
    });

    testWidgets('a click gives the page the focus back', (tester) async {
      await tester.pumpWidget(page(showVisualizer: true));
      await tester.pump();
      final focus = FocusManager.instance.primaryFocus;
      left.requestFocus();
      await tester.pump();
      expect(left.hasPrimaryFocus, isTrue);

      await tester.tap(find.byType(ColoredBox).first);
      await tester.pump();
      expect(FocusManager.instance.primaryFocus, same(focus));
    });

    testWidgets('the plain wall binds no keys and does not take the focus', (
      tester,
    ) async {
      await tester.pumpWidget(page(showVisualizer: false));
      await tester.pump();
      left.requestFocus();
      await tester.pump();

      await tester.sendKeyEvent(LogicalKeyboardKey.keyR);
      expect((nexts, previouses, randoms), (0, 0, 0));
      expect(left.hasPrimaryFocus, isTrue);
    });
  });

  group('with a remote', () {
    testWidgets('left and right move the focus between the controls, the '
        'scene stays, and nothing unseen takes the focus', (tester) async {
      debugIsTvOS = true;
      await tester.pumpWidget(page(showVisualizer: true));
      await tester.pumpAndSettle();
      expect(left.hasPrimaryFocus, isTrue);

      await tester.sendKeyEvent(LogicalKeyboardKey.arrowRight);
      await tester.pumpAndSettle();
      expect(right.hasPrimaryFocus, isTrue);
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowLeft);
      await tester.pumpAndSettle();
      expect(left.hasPrimaryFocus, isTrue);
      await tester.sendKeyEvent(LogicalKeyboardKey.keyR);
      expect((nexts, previouses, randoms), (0, 0, 0));

      expect(find.byType(CallbackShortcuts), findsNothing);
    });
  });

  testWidgets('the menu of scenes lists the checked ones, marks the one on '
      'screen and names the wall', (tester) async {
    VisualizerScene scene(String path, String name, {bool enabled = true}) =>
        VisualizerScene(
          path: path,
          name: name,
          group: '',
          builtin: true,
          enabled: enabled,
          inputs: VisualizerSceneInputs.spectrum,
        );
    final chosen = <String>[];
    final items = sceneMenuItems(
      scenes: [
        scene(kCoverWallScenePath, 'app'),
        scene('builtin:Meadow', 'Meadow'),
        scene('builtin:Growth', 'Growth', enabled: false),
      ],
      current: 'builtin:Meadow',
      coverWall: 'The wall',
      onSelected: chosen.add,
    ).cast<MenuFlyoutItem>();

    expect([for (final item in items) (item.text as Text).data], [
      'The wall',
      'Meadow',
    ]);
    expect(items[0].leading, isNull);
    expect((items[1].leading as Icon).icon, Symbols.check);
    items[1].onPressed!();
    items[0].onPressed!();
    expect(chosen, ['builtin:Meadow', kCoverWallScenePath]);
  });
}
