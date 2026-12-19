import 'package:flutter_test/flutter_test.dart';

import '../../constants/configurations.dart';
import '../../main.dart' show cafeMode;
import '../../providers/visualizer_lab.dart';
import '../../utils/platform.dart';
import '../../utils/settings_manager.dart';
import '../../utils/visualizer_supported.dart';

/// Lets the provider read what was saved, which it does one value after
/// another.
Future<void> _loaded() async {
  for (var i = 0; i < 50; i++) {
    await Future<void>.delayed(Duration.zero);
  }
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  setUpAll(() async {
    cafeMode = false;
    SettingsManager.useInMemoryForTesting();
    await SettingsManager().setValue<num>(kVisualizerLabLabelWidthKey, 123);
  });

  tearDown(() {
    debugIsTvOS = null;
    debugTvOSVisualizerDefine = null;
  });

  test('the lab reads what was saved for it where it is shown', () async {
    final lab = VisualizerLabProvider();
    addTearDown(lab.dispose);
    await _loaded();

    expect(lab.labelWidth, 123);
  });

  test('the lab reads nothing with a remote, where it is hidden, also in a '
      'build that offers the visualizer', () async {
    debugIsTvOS = true;
    debugTvOSVisualizerDefine = true;
    final lab = VisualizerLabProvider();
    addTearDown(lab.dispose);
    var changes = 0;
    lab.addListener(() => changes += 1);
    await _loaded();

    expect(lab.labelWidth, isNull);
    expect(lab.enabled, isFalse);
    expect(changes, 0);
  });

  test('the lab reads nothing in a build that does not offer the '
      'visualizer', () async {
    debugIsTvOS = true;
    debugTvOSVisualizerDefine = false;
    final lab = VisualizerLabProvider();
    addTearDown(lab.dispose);
    await _loaded();

    expect(lab.labelWidth, isNull);
  });
}
