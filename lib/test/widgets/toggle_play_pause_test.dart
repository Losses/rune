import 'dart:async';

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:rinf/rinf.dart';

import '../../bindings/bindings.dart';
import '../../providers/status.dart';
import '../../widgets/playback_controller/constants/controller_items.dart';

void main() {
  testWidgets('Play/Pause says that it did nothing while nothing is ready to '
      'play', (tester) async {
    final messages = StreamController<RustSignalPack<PlaybackStatus>>();
    addTearDown(messages.close);
    final status = PlaybackStatusProvider(statusStream: messages.stream);
    addTearDown(status.dispose);
    await tester.pumpWidget(
      ChangeNotifierProvider<PlaybackStatusProvider>.value(
        value: status,
        child: const SizedBox(),
      ),
    );

    expect(status.notReady, isTrue);
    expect(togglePlayPause(tester.element(find.byType(SizedBox))), isFalse);
  });

  test('the shortcut of the control and the key of a remote do the same', () {
    final toggle = controllerItems.firstWhere((item) => item.id == 'toggle');
    expect(toggle.onShortcut, same(togglePlayPause));
  });
}
