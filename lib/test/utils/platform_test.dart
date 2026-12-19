import 'package:flutter_test/flutter_test.dart';

import '../../utils/platform.dart';
import '../../utils/visualizer_supported.dart';

void main() {
  test('tells iPhones, iPads and iOS apps on a Mac apart', () {
    expect(iosDeviceOf(model: 'iPhone', onMac: false), IosDevice.iPhone);
    expect(iosDeviceOf(model: 'iPod touch', onMac: false), IosDevice.iPhone);
    expect(iosDeviceOf(model: 'iPad', onMac: false), IosDevice.iPad);
    expect(iosDeviceOf(model: 'iPad', onMac: true), IosDevice.mac);
    expect(iosDeviceOf(model: 'iPhone', onMac: true), IosDevice.mac);
  });

  test('a test host is not tvOS unless a test says so', () {
    addTearDown(() => debugIsTvOS = null);
    expect(isTvOS, isFalse);
    debugIsTvOS = true;
    expect(isTvOS, isTrue);
    debugIsTvOS = null;
    expect(isTvOS, isFalse);
  });

  test('tvOS has the visualizer only in a build made with its define', () {
    addTearDown(() {
      debugIsTvOS = null;
      debugTvOSVisualizerDefine = null;
    });
    expect(isVisualizerSupported, isTrue);
    debugIsTvOS = true;
    expect(isVisualizerSupported, isFalse);
    debugTvOSVisualizerDefine = true;
    expect(isVisualizerSupported, isTrue);
    debugTvOSVisualizerDefine = false;
    expect(isVisualizerSupported, isFalse);
  });

  test('the define for tvOS changes nothing on other platforms', () {
    addTearDown(() => debugTvOSVisualizerDefine = null);
    debugTvOSVisualizerDefine = false;
    expect(isVisualizerSupported, isTrue);
    debugTvOSVisualizerDefine = true;
    expect(isVisualizerSupported, isTrue);
  });
}
