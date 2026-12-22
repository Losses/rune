import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter_test/flutter_test.dart';

import '../../screens/lyrics/widgets/gradient_mask.dart';

Widget _wrap(Widget child) {
  return FluentTheme(
    data: FluentThemeData(brightness: Brightness.dark),
    child: Directionality(
      textDirection: TextDirection.ltr,
      child: Center(child: child),
    ),
  );
}

void main() {
  testWidgets(
    'GradientMask preserves dstIn blend mode and reuses shader for identical bounds',
    (tester) async {
      await tester.pumpWidget(
        _wrap(
          const SizedBox(
            width: 200,
            height: 100,
            child: GradientMask(
              percentage: 30,
              child: ColoredBox(color: Colors.white),
            ),
          ),
        ),
      );

      final mask1 = tester.widget<ShaderMask>(find.byType(ShaderMask));
      expect(mask1.blendMode, BlendMode.dstIn);

      const boundsA = Rect.fromLTWH(0, 0, 200, 100);
      const boundsB = Rect.fromLTWH(0, 0, 240, 100);

      final shader1 = mask1.shaderCallback(boundsA);
      final shader2 = mask1.shaderCallback(boundsA);
      expect(identical(shader1, shader2), isTrue);

      final shader3 = mask1.shaderCallback(boundsB);
      expect(identical(shader1, shader3), isFalse);

      final shader4 = mask1.shaderCallback(boundsB);
      expect(identical(shader3, shader4), isTrue);

      // Changing percentage invalidates the cached shader even for identical bounds.
      await tester.pumpWidget(
        _wrap(
          const SizedBox(
            width: 200,
            height: 100,
            child: GradientMask(
              percentage: 20,
              child: ColoredBox(color: Colors.white),
            ),
          ),
        ),
      );

      final mask2 = tester.widget<ShaderMask>(find.byType(ShaderMask));
      final shader5 = mask2.shaderCallback(boundsB);
      expect(identical(shader3, shader5), isFalse);
    },
  );
}
