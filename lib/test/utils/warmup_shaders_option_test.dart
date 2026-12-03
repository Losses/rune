import 'package:flutter_test/flutter_test.dart';

import '../../utils/warmup_shaders_option.dart';

void main() {
  test('the argument is --warmup-shaders', () {
    expect(warmupShadersArgument, '--warmup-shaders');
  });

  test('only the exact argument launches the silent shader warmup', () {
    expect(warmupShadersAtLaunch(const []), isFalse);
    expect(warmupShadersAtLaunch(const ['--warmup-shaders']), isTrue);
    expect(
      warmupShadersAtLaunch(const ['--profile', 'a', warmupShadersArgument]),
      isTrue,
    );
    expect(warmupShadersAtLaunch(const ['--warmup-shaders=1']), isFalse);
    expect(warmupShadersAtLaunch(const ['warmup-shaders']), isFalse);
  });
}
