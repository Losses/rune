import 'dart:async';
import 'dart:convert';
import 'dart:io';

import '../constants/configurations.dart';
import '../providers/visualizer_tier.dart';
import '../widgets/visualizer/engine/shader_warmup.dart';
import 'rune_log.dart';
import 'settings_manager.dart';
import 'warmup_shaders_option.dart';

/// Identifies the running executable, so shaders warmed for one build are
/// warmed again after an update.
String executableBuildSignature() {
  try {
    final stat = File(Platform.resolvedExecutable).statSync();
    return '${stat.modified.millisecondsSinceEpoch}:${stat.size}';
  } catch (_) {
    return 'unknown';
  }
}

/// The tier the silent warmup compiles for: an explicit `--warmup-tier` launch
/// argument from the parent process wins, then the user's persisted override,
/// and finally the platform default.
Future<VisualizerTier> resolveWarmupTier(
  SettingsManager settings, {
  List<String> arguments = const [],
}) async {
  final argTier = VisualizerTier.fromStorage(warmupTierAtLaunch(arguments));
  if (argTier != null) return argTier;
  final saved = await settings.getValue<String>(kVisualizerTierOverrideKey);
  return VisualizerTier.fromStorage(saved) ??
      VisualizerTierProvider.defaultPlatformTier();
}

/// The signature of [VisualizerShaderWarmup.start].
typedef ShaderWarmupStart =
    Future<void> Function({
      required VisualizerTier tier,
      required Set<String> disabledScenePaths,
      required String buildSignature,
      List<String>? assets,
      ShaderWarmupProgressCallback? onProgress,
    });

/// Runs one silent warmup pass without an artificial compile timeout, emitting
/// single-line JSON progress events to stdout (`{"event":"progress",...}` and
/// `{"event":"done"}`), then exits with code 0 whatever happened so a failed
/// shader never fails an installer. [exitProcess], [writeLine], and
/// [settleDelay] are injectable for tests.
Future<void> runShaderWarmupMode({
  required ShaderWarmupStart start,
  required Future<VisualizerTier> Function() resolveTier,
  required String buildSignature,
  required void Function(int code) exitProcess,
  List<String> arguments = const [],
  Set<String>? disabledScenePaths,
  List<String>? assets,
  void Function(String line)? writeLine,
  Duration settleDelay = const Duration(seconds: 1),
}) async {
  final emit = writeLine ?? _safeWriteStdoutLine;
  final effectiveDisabled =
      disabledScenePaths ?? warmupDisabledScenesAtLaunch(arguments);
  final effectiveAssets = assets ?? warmupAssetsAtLaunch(arguments);
  try {
    final tier = await resolveTier();
    await start(
      tier: tier,
      disabledScenePaths: effectiveDisabled,
      buildSignature: buildSignature,
      assets: effectiveAssets.isEmpty ? null : effectiveAssets,
      onProgress: (completed, total, asset) {
        emit(
          jsonEncode(<String, Object?>{
            'event': 'progress',
            'completed': completed,
            'total': total,
            'asset': asset,
          }),
        );
      },
    );
  } on Object catch (error) {
    warn$('Shader warmup mode did not finish: $error');
  }
  emit(jsonEncode(const <String, Object?>{'event': 'done'}));
  // The GPU driver writes its shader cache from background threads; give
  // those writes a moment to land before the process goes away.
  await Future<void>.delayed(settleDelay);
  exitProcess(0);
}

void _safeWriteStdoutLine(String line) {
  try {
    stdout.writeln(line);
  } catch (_) {
    // Detached GUI launches without a stdout pipe must not fail warmup.
  }
}
