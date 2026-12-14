/// The argument that launches Rune as a silent shader warmup: no window, no
/// tray, no Rust hub. It compiles the visualizer's shaders into the GPU's
/// disk cache (ANGLE/D3D11 on Windows) and exits, so the first visualizer
/// frame after an install does not stutter.
const warmupShadersArgument = '--warmup-shaders';

/// Optional argument specifying the parent process ID so the Windows
/// `--warmup-shaders` helper can terminate immediately if its parent crashes.
const warmupParentPidArgument = '--parent-pid';

/// Optional argument specifying the target visualizer tier (e.g. `t2`) for
/// `--warmup-shaders` launches spawned by the main process.
const warmupTierArgument = '--warmup-tier';

/// Optional argument specifying comma-separated disabled scene paths (e.g.
/// `builtin:CRT Wall,builtin:Paperclip`) for `--warmup-shaders` launches
/// spawned by the main process.
const warmupDisabledScenesArgument = '--warmup-disabled-scenes';

/// Optional argument specifying comma-separated shader asset paths for targeted
/// `--warmup-shaders` worker launches spawned by the parent coordinator.
const warmupAssetsArgument = '--warmup-assets';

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

/// The disabled scene paths passed via
/// `--warmup-disabled-scenes=<comma-separated>` or
/// `--warmup-disabled-scenes <comma-separated>`, or an empty set when absent.
Set<String> warmupDisabledScenesAtLaunch(List<String> arguments) {
  const prefix = '$warmupDisabledScenesArgument=';
  String? raw;
  for (var i = 0; i < arguments.length; i++) {
    final arg = arguments[i];
    if (arg == warmupDisabledScenesArgument) {
      raw = i + 1 < arguments.length ? arguments[i + 1] : null;
      break;
    }
    if (arg.startsWith(prefix)) {
      raw = arg.substring(prefix.length);
      break;
    }
  }
  if (raw == null || raw.isEmpty) return const <String>{};
  final result = <String>{};
  for (final part in raw.split(',')) {
    final trimmed = part.trim();
    if (trimmed.isNotEmpty) {
      result.add(trimmed);
    }
  }
  return result;
}

/// The ordered, deduplicated shader asset paths passed via
/// `--warmup-assets=<comma-separated>` or `--warmup-assets <comma-separated>`,
/// or an empty list when absent.
List<String> warmupAssetsAtLaunch(List<String> arguments) {
  const prefix = '$warmupAssetsArgument=';
  String? raw;
  for (var i = 0; i < arguments.length; i++) {
    final arg = arguments[i];
    if (arg == warmupAssetsArgument) {
      raw = i + 1 < arguments.length ? arguments[i + 1] : null;
      break;
    }
    if (arg.startsWith(prefix)) {
      raw = arg.substring(prefix.length);
      break;
    }
  }
  if (raw == null || raw.isEmpty) return const <String>[];
  final result = <String>[];
  final seen = <String>{};
  for (final part in raw.split(',')) {
    final trimmed = part.trim();
    if (trimmed.isNotEmpty && seen.add(trimmed)) {
      result.add(trimmed);
    }
  }
  return result;
}
