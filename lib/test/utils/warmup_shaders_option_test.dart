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

  test('warmupDisabledScenesAtLaunch parses comma-separated disabled scenes', () {
    expect(warmupDisabledScenesAtLaunch(const []), isEmpty);
    expect(
      warmupDisabledScenesAtLaunch(const ['--warmup-disabled-scenes=']),
      isEmpty,
    );
    expect(
      warmupDisabledScenesAtLaunch(const [
        '--warmup-shaders',
        '--warmup-disabled-scenes=builtin:CRT Wall,builtin:Paperclip',
      ]),
      {'builtin:CRT Wall', 'builtin:Paperclip'},
    );
    expect(
      warmupDisabledScenesAtLaunch(const [
        '--warmup-disabled-scenes',
        ' builtin:Neon Street , , builtin:CRT Wall ',
      ]),
      {'builtin:Neon Street', 'builtin:CRT Wall'},
    );
  });

  test('warmupAssetsAtLaunch parses ordered, deduplicated shader assets', () {
    expect(warmupAssetsAtLaunch(const []), isEmpty);
    expect(warmupAssetsAtLaunch(const ['--warmup-assets=']), isEmpty);
    expect(
      warmupAssetsAtLaunch(const [
        '--warmup-shaders',
        '--warmup-assets=lib/shaders/visualizer/armillary.frag,lib/shaders/visualizer/torii_sea.frag,lib/shaders/visualizer/armillary.frag',
      ]),
      [
        'lib/shaders/visualizer/armillary.frag',
        'lib/shaders/visualizer/torii_sea.frag',
      ],
    );
    expect(
      warmupAssetsAtLaunch(const [
        '--warmup-assets',
        ' lib/shaders/visualizer/composite.frag , , lib/shaders/visualizer/bloom.frag ',
      ]),
      [
        'lib/shaders/visualizer/composite.frag',
        'lib/shaders/visualizer/bloom.frag',
      ],
    );
  });
}
