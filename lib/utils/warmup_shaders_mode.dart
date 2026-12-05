import 'dart:async';
import 'dart:io';

import '../constants/configurations.dart';
import '../providers/visualizer_tier.dart';
import 'rune_log.dart';
import 'settings_manager.dart';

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

/// The tier the silent warmup compiles for: the user's persisted override, or
/// the platform default. The GPU catalog lookup lives in the Rust hub, which
/// the warmup mode never starts, so the detected tier is not available here.
Future<VisualizerTier> resolveWarmupTier(SettingsManager settings) async {
  final saved = await settings.getValue<String>(kVisualizerTierOverrideKey);
  return VisualizerTier.fromStorage(saved) ??
      VisualizerTierProvider.defaultPlatformTier();
}

/// The signature of [VisualizerShaderWarmup.start].
typedef ShaderWarmupStart = Future<void> Function({
  required VisualizerTier tier,
  required Set<String> disabledScenePaths,
  required String buildSignature,
});

/// Runs one silent warmup pass, then exits with code 0 whatever happened: a
/// failed shader or a stuck step must never fail an installer or hang it.
/// [exitProcess] and the delays are injectable for tests.
Future<void> runShaderWarmupMode({
  required ShaderWarmupStart start,
  required Future<VisualizerTier> Function() resolveTier,
  required String buildSignature,
  required void Function(int code) exitProcess,
  // A cold FXC compile of the slowest scenes (CRT Wall, Paperclip) can take
  // minutes each on a laptop CPU; 15 minutes lets a full pass finish.
  Duration timeout = const Duration(minutes: 15),
  Duration settleDelay = const Duration(seconds: 1),
}) async {
  try {
    await Future<void>(() async {
      final tier = await resolveTier();
      await start(
        tier: tier,
        disabledScenePaths: const <String>{},
        buildSignature: buildSignature,
      );
    }).timeout(timeout);
  } on Object catch (error) {
    warn$('Shader warmup mode did not finish: $error');
  }
  // The GPU driver writes its shader cache from background threads; give
  // those writes a moment to land before the process goes away.
  await Future<void>.delayed(settleDelay);
  exitProcess(0);
}
