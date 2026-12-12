/// The argument that launches Rune as a silent shader warmup: no window, no
/// tray, no Rust hub. It compiles the visualizer's shaders into the GPU's
/// disk cache (ANGLE/D3D11 on Windows) and exits, so the first visualizer
/// frame after an install does not stutter.
const warmupShadersArgument = '--warmup-shaders';

/// Optional argument specifying the target visualizer tier (e.g. `t2`) for
/// `--warmup-shaders` launches spawned by the main process.
const warmupTierArgument = '--warmup-tier';

/// Whether the app was launched to warm shaders and exit.
bool warmupShadersAtLaunch(List<String> arguments) =>
    arguments.contains(warmupShadersArgument);

/// The tier storage value passed via `--warmup-tier <tier>` or
/// `--warmup-tier=<tier>`, or null when absent.
String? warmupTierAtLaunch(List<String> arguments) {
  const prefix = '$warmupTierArgument=';
  for (var i = 0; i < arguments.length; i++) {
    final arg = arguments[i];
    if (arg == warmupTierArgument) {
      return i + 1 < arguments.length ? arguments[i + 1] : null;
    }
    if (arg.startsWith(prefix)) {
      final value = arg.substring(prefix.length);
      return value.isEmpty ? null : value;
    }
  }
  return null;
}
