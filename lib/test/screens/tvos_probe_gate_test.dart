import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:rune/config/navigation.dart';
import 'package:rune/config/routes.dart';
import 'package:rune/screens/settings_laboratory/tvos_probes/tvos_probe_channel.dart';
import 'package:rune/screens/settings_laboratory/tvos_probes/tvos_probe_page.dart';
import 'package:rune/screens/settings_laboratory/tvos_probes/tvos_probes_gate.dart';
import 'package:rune/utils/navigation/navigation_item.dart';
import 'package:rune/utils/platform.dart';

bool _hasProbeItem(List<NavigationItem> items) => items.any(
  (item) => item.path == tvosProbesRoute || _hasProbeItem(item.children ?? []),
);

void main() {
  // Tests run a debug build without the probe define, which is what a normal
  // debug build for Apple TV is.
  setUp(() => debugIsTvOS = true);
  tearDown(() => debugIsTvOS = null);

  test('a build without the probe define has no way to the probe page', () {
    expect(tvosProbesEnabled, isFalse);
    expect(routes.containsKey(tvosProbesRoute), isFalse);
    expect(_hasProbeItem(navigationItems), isFalse);
  });

  testWidgets('the probe page shows and calls nothing without the define', (
    tester,
  ) async {
    const channel = MethodChannel('rune_gl_texture/tvos_probe');
    final calls = <String>[];
    tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(channel, (
      call,
    ) async {
      calls.add(call.method);
      return null;
    });
    addTearDown(
      () => tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
        channel,
        null,
      ),
    );

    await tester.pumpWidget(
      const FluentApp(home: TvosProbePage(probe: TvosProbeChannel(channel))),
    );
    await tester.pump(const Duration(seconds: 1));

    expect(find.byType(Texture), findsNothing);
    expect(find.byType(Button), findsNothing);
    expect(calls, isEmpty);

    await tester.pumpWidget(const SizedBox.shrink());
    await tester.pump();
    expect(calls, isEmpty);
  });
}
