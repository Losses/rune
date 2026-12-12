import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:flutter/foundation.dart';

import '../../../providers/visualizer_tier.dart';
import '../../../utils/profile_option.dart';
import '../../../utils/rune_log.dart';
import '../../../utils/warmup_shaders_option.dart';
import 'shader_warmup.dart';

/// Immutable snapshot of background shader warmup progress reported by the
/// Windows `--warmup-shaders` helper process.
@immutable
class ShaderWarmupProgress {
  const ShaderWarmupProgress({
    this.running = false,
    this.completed = 0,
    this.total = 0,
    this.currentAsset,
  });

  final bool running;
  final int completed;
  final int total;
  final String? currentAsset;

  /// Whether a valid total shader count has been reported.
  bool get hasCounts => total > 0;

  @override
  bool operator ==(Object other) =>
      other is ShaderWarmupProgress &&
      other.running == running &&
      other.completed == completed &&
      other.total == total &&
      other.currentAsset == currentAsset;

  @override
  int get hashCode => Object.hash(running, completed, total, currentAsset);
}

/// Parsed single-line JSON event emitted on stdout by `--warmup-shaders`.
sealed class WarmupProcessEvent {
  const WarmupProcessEvent();
}

final class WarmupProgressEvent extends WarmupProcessEvent {
  const WarmupProgressEvent({
    required this.completed,
    required this.total,
    required this.asset,
  });

  final int completed;
  final int total;
  final String asset;
}

final class WarmupDoneEvent extends WarmupProcessEvent {
  const WarmupDoneEvent();
}

/// Parses one stdout line from `--warmup-shaders`. Non-JSON log noise and
/// unrecognized events return null.
WarmupProcessEvent? parseWarmupProgressLine(String line) {
  final trimmed = line.trim();
  if (!trimmed.startsWith('{') || !trimmed.endsWith('}')) return null;
  Object? decoded;
  try {
    decoded = jsonDecode(trimmed);
  } on FormatException {
    return null;
  }
  if (decoded is! Map<String, Object?>) return null;
  final event = decoded['event'];
  if (event == 'done') {
    return const WarmupDoneEvent();
  }
  if (event == 'progress') {
    final completed = decoded['completed'];
    final total = decoded['total'];
    final asset = decoded['asset'];
    if (completed is int && total is int && total > 0) {
      return WarmupProgressEvent(
        completed: completed.clamp(0, total),
        total: total,
        asset: asset is String ? asset : '',
      );
    }
  }
  return null;
}

/// Spawns and tracks the out-of-process `--warmup-shaders` child on Windows so
/// ANGLE/FXC shader compilation never blocks the main process's Raster thread
/// during library scans or MSIX first-launch.
class WindowsShaderWarmupProcess {
  WindowsShaderWarmupProcess._({
    Future<Process> Function(String executable, List<String> arguments)?
    startProcess,
    Future<bool> Function({
      required VisualizerTier tier,
      required Set<String> disabledScenePaths,
      required String buildSignature,
    })?
    isAlreadyWarmed,
    String Function()? executablePath,
    Duration stallTimeout = defaultStallTimeout,
  }) : _startProcess = startProcess ?? Process.start,
       _isAlreadyWarmed = isAlreadyWarmed ?? VisualizerShaderWarmup.isWarmedFor,
       _executablePath = executablePath ?? (() => Platform.resolvedExecutable),
       _stallTimeout = stallTimeout;

  /// Default parent-side stall watchdog duration: if no progress or done event
  /// arrives from the child for this long, the child is killed cleanly so the
  /// coordinator never hangs indefinitely.
  static const Duration defaultStallTimeout = Duration(seconds: 180);

  static final WindowsShaderWarmupProcess instance =
      WindowsShaderWarmupProcess._();

  @visibleForTesting
  factory WindowsShaderWarmupProcess.forTesting({
    required Future<Process> Function(
      String executable,
      List<String> arguments,
    )
    startProcess,
    Future<bool> Function({
      required VisualizerTier tier,
      required Set<String> disabledScenePaths,
      required String buildSignature,
    })?
    isAlreadyWarmed,
    String Function()? executablePath,
    Duration stallTimeout = defaultStallTimeout,
  }) => WindowsShaderWarmupProcess._(
    startProcess: startProcess,
    isAlreadyWarmed:
        isAlreadyWarmed ??
        ({
          required VisualizerTier tier,
          required Set<String> disabledScenePaths,
          required String buildSignature,
        }) async => false,
    executablePath: executablePath ?? () => 'rune.exe',
    stallTimeout: stallTimeout,
  );

  final Future<Process> Function(String executable, List<String> arguments)
  _startProcess;
  final Future<bool> Function({
    required VisualizerTier tier,
    required Set<String> disabledScenePaths,
    required String buildSignature,
  })
  _isAlreadyWarmed;
  final String Function() _executablePath;
  final Duration _stallTimeout;

  /// Live progress of the active background warmup subprocess, if any.
  final ValueNotifier<ShaderWarmupProgress> progress = ValueNotifier(
    const ShaderWarmupProgress(),
  );

  Process? _process;
  String? _activeSignature;
  bool _starting = false;
  int _generation = 0;
  StreamSubscription<String>? _stdoutSub;
  StreamSubscription<List<int>>? _stderrSub;
  Timer? _watchdogTimer;

  /// Whether a warmup subprocess is currently starting or running.
  bool get isRunning => _starting || _process != null;

  /// The build+tier signature of the active warmup subprocess, if any.
  String? get activeSignature => _activeSignature;

  /// Starts a background `--warmup-shaders` subprocess for [tier] and
  /// [buildSignature] unless all shaders are already warmed or a matching
  /// subprocess is already in flight.
  Future<void> start({
    required VisualizerTier tier,
    required Set<String> disabledScenePaths,
    required String buildSignature,
    String? profile,
  }) async {
    final signature = VisualizerShaderWarmup.signatureFor(buildSignature, tier);
    if ((_starting || _process != null) && _activeSignature == signature) {
      return;
    }
    final alreadyWarmed = await _isAlreadyWarmed(
      tier: tier,
      disabledScenePaths: disabledScenePaths,
      buildSignature: buildSignature,
    );
    if (alreadyWarmed) return;
    if ((_starting || _process != null) && _activeSignature == signature) {
      return;
    }
    if (_starting || _process != null) {
      cancel();
    }

    final generation = ++_generation;
    _starting = true;
    _activeSignature = signature;
    progress.value = const ShaderWarmupProgress(running: true);

    final sortedDisabled = disabledScenePaths
        .map((path) => path.trim())
        .where((path) => path.isNotEmpty)
        .toList()
      ..sort();
    final arguments = <String>[
      warmupShadersArgument,
      '$warmupParentPidArgument=$pid',
      warmupTierArgument,
      tier.storageValue,
      if (sortedDisabled.isNotEmpty)
        '$warmupDisabledScenesArgument=${sortedDisabled.join(',')}',
      if (profile != null && profile.isNotEmpty) ...[profileArgument, profile],
    ];

    final Process process;
    try {
      process = await _startProcess(_executablePath(), arguments);
    } on Object catch (error) {
      if (_generation == generation) {
        _starting = false;
        _activeSignature = null;
        progress.value = const ShaderWarmupProgress();
      }
      warn$('Could not launch background shader warmup process: $error');
      return;
    }

    if (_generation != generation) {
      _killSilently(process);
      return;
    }

    _starting = false;
    _process = process;
    _resetWatchdog(generation);

    _stdoutSub = process.stdout
        .transform(utf8.decoder)
        .transform(const LineSplitter())
        .listen(
          (line) => _handleLine(generation, line),
          onError: (_) {},
          cancelOnError: false,
        );
    // Drain stderr so the child never blocks on a full pipe buffer.
    _stderrSub = process.stderr.listen((_) {}, onError: (_) {});

    unawaited(
      process.exitCode
          .then((_) {
            if (_generation == generation) {
              _cleanupActive();
            }
          })
          .catchError((Object _) {
            if (_generation == generation) {
              _cleanupActive();
            }
          }),
    );
  }

  void _resetWatchdog(int generation) {
    _watchdogTimer?.cancel();
    _watchdogTimer = Timer(_stallTimeout, () {
      if (_generation != generation) return;
      final stalled = _process;
      if (stalled == null) return;
      warn$(
        'Background shader warmup process stalled for '
        '${_stallTimeout.inSeconds}s; terminating.',
      );
      _generation += 1;
      _cleanupActive();
      _killSilently(stalled);
    });
  }

  void _handleLine(int generation, String line) {
    if (_generation != generation) return;
    final event = parseWarmupProgressLine(line);
    if (event == null) return;
    switch (event) {
      case WarmupProgressEvent(:final completed, :final total, :final asset):
        _resetWatchdog(generation);
        progress.value = ShaderWarmupProgress(
          running: true,
          completed: completed,
          total: total,
          currentAsset: asset.isEmpty ? null : asset,
        );
      case WarmupDoneEvent():
        _watchdogTimer?.cancel();
        _watchdogTimer = null;
        progress.value = const ShaderWarmupProgress();
    }
  }

  /// Terminates any running warmup subprocess and resets progress state.
  void cancel() {
    _generation += 1;
    final process = _process;
    _cleanupActive();
    if (process != null) {
      _killSilently(process);
    }
  }

  void _cleanupActive() {
    _watchdogTimer?.cancel();
    _watchdogTimer = null;
    _starting = false;
    _process = null;
    _activeSignature = null;
    final stdoutSub = _stdoutSub;
    _stdoutSub = null;
    if (stdoutSub != null) {
      unawaited(stdoutSub.cancel());
    }
    final stderrSub = _stderrSub;
    _stderrSub = null;
    if (stderrSub != null) {
      unawaited(stderrSub.cancel());
    }
    if (progress.value.running) {
      progress.value = const ShaderWarmupProgress();
    }
  }

  static void _killSilently(Process process) {
    try {
      process.kill();
    } catch (_) {
      // Process may have already exited.
    }
  }
}
