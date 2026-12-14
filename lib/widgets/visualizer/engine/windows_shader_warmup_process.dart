import 'dart:async';
import 'dart:convert';
import 'dart:ffi';
import 'dart:io';
import 'dart:math' as math;

import 'package:flutter/foundation.dart';

import '../../../providers/visualizer_tier.dart';
import '../../../utils/profile_option.dart';
import '../../../utils/rune_log.dart';
import '../../../utils/warmup_shaders_option.dart';
import 'shader_warmup.dart';

/// Immutable snapshot of background shader warmup progress reported by the
/// Windows `--warmup-shaders` worker coordinator.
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

/// System RAM safety floor reserved for the OS, Rune UI, and audio playback.
const int kWarmupReservedMemoryMb = 2048;

/// Approximate peak memory budget per concurrent heavy FXC shader worker.
const int kWarmupPerWorkerMemoryMb = 700;

/// Maximum concurrent shader warmup workers permitted on high-memory machines.
const int kWarmupMaxWorkers = 4;

/// Computes the allowed number of concurrent shader warmup workers given
/// real-time [availableMemoryMb] and logical [processorCount].
int computeWarmupConcurrency({
  required int? availableMemoryMb,
  required int processorCount,
}) {
  if (availableMemoryMb == null) return 1;
  final budgetMb = math.max(0, availableMemoryMb - kWarmupReservedMemoryMb);
  if (budgetMb < kWarmupPerWorkerMemoryMb) return 1;
  final maxByRam = budgetMb ~/ kWarmupPerWorkerMemoryMb;
  final maxByCpu = math.max(1, processorCount ~/ 2);
  return math.min(maxByRam, maxByCpu).clamp(1, kWarmupMaxWorkers);
}

/// Heavy FXC shader stems that are scheduled after lightweight shaders so
/// fast scenes become ready first.
const List<String> kHeavyWarmupShaderStems = <String>[
  'growth_view',
  'growth_depth',
  'torii_sea',
  'crt_wall_view',
  'neon_street_arch',
  'neon_street_street',
];

/// Whether [asset] matches one of the heavy FXC shaders that should compile
/// after lightweight shaders.
bool isHeavyWarmupShaderAsset(String asset) {
  for (final stem in kHeavyWarmupShaderStems) {
    if (asset.contains(stem)) return true;
  }
  return false;
}

/// Partitions [assets] so lightweight shaders compile before heavy shaders,
/// preserving relative order within each bucket and deduplicating entries.
List<String> orderWarmupAssets(Iterable<String> assets) {
  final light = <String>[];
  final heavy = <String>[];
  final seen = <String>{};
  for (final asset in assets) {
    if (asset.isEmpty || !seen.add(asset)) continue;
    if (isHeavyWarmupShaderAsset(asset)) {
      heavy.add(asset);
    } else {
      light.add(asset);
    }
  }
  return <String>[...light, ...heavy];
}

final class _MemoryStatusEx extends Struct {
  @Uint32()
  external int dwLength;

  @Uint32()
  external int dwMemoryLoad;

  @Uint64()
  external int ullTotalPhys;

  @Uint64()
  external int ullAvailPhys;

  @Uint64()
  external int ullTotalPageFile;

  @Uint64()
  external int ullAvailPageFile;

  @Uint64()
  external int ullTotalVirtual;

  @Uint64()
  external int ullAvailVirtual;

  @Uint64()
  external int ullAvailExtendedVirtual;
}

typedef _LocalAllocNative = Pointer<Void> Function(Uint32 uFlags, IntPtr uBytes);
typedef _LocalAllocDart = Pointer<Void> Function(int uFlags, int uBytes);
typedef _LocalFreeNative = Pointer<Void> Function(Pointer<Void> hMem);
typedef _LocalFreeDart = Pointer<Void> Function(Pointer<Void> hMem);
typedef _GlobalMemoryStatusExNative =
    Int32 Function(Pointer<_MemoryStatusEx> lpBuffer);
typedef _GlobalMemoryStatusExDart =
    int Function(Pointer<_MemoryStatusEx> lpBuffer);

/// Queries real-time available physical RAM in megabytes on Windows via
/// `kernel32.dll` `GlobalMemoryStatusEx`. Returns null on non-Windows or any
/// FFI error so callers fall back gracefully to 1 worker.
int? queryWindowsAvailableMemoryMb() {
  if (!Platform.isWindows) return null;
  try {
    final kernel32 = DynamicLibrary.open('kernel32.dll');
    final localAlloc = kernel32
        .lookupFunction<_LocalAllocNative, _LocalAllocDart>('LocalAlloc');
    final localFree = kernel32
        .lookupFunction<_LocalFreeNative, _LocalFreeDart>('LocalFree');
    final globalMemoryStatusEx = kernel32
        .lookupFunction<
          _GlobalMemoryStatusExNative,
          _GlobalMemoryStatusExDart
        >('GlobalMemoryStatusEx');

    const lmemZeroInit = 0x0040;
    final structSize = sizeOf<_MemoryStatusEx>();
    final rawPtr = localAlloc(lmemZeroInit, structSize);
    if (rawPtr == nullptr) return null;
    try {
      final statusPtr = rawPtr.cast<_MemoryStatusEx>();
      statusPtr.ref.dwLength = structSize;
      final ok = globalMemoryStatusEx(statusPtr);
      if (ok == 0) return null;
      return statusPtr.ref.ullAvailPhys ~/ (1024 * 1024);
    } finally {
      localFree(rawPtr);
    }
  } catch (_) {
    return null;
  }
}

class _ActiveWorker {
  _ActiveWorker(this.asset);

  final String asset;
  Process? process;
  StreamSubscription<String>? stdoutSub;
  StreamSubscription<List<int>>? stderrSub;
  int lastCompleted = 0;

  void cleanup({bool kill = false}) {
    final subOut = stdoutSub;
    stdoutSub = null;
    if (subOut != null) {
      unawaited(subOut.cancel());
    }
    final subErr = stderrSub;
    stderrSub = null;
    if (subErr != null) {
      unawaited(subErr.cancel());
    }
    final proc = process;
    process = null;
    if (kill && proc != null) {
      try {
        proc.kill();
      } catch (_) {
        // Process may have already exited.
      }
    }
  }
}

class _AssetWaiter {
  _AssetWaiter(this.assets, this.completer);

  final Set<String> assets;
  final Completer<void> completer;
}

/// Coordinates memory-aware parallel `--warmup-shaders` worker subprocesses on
/// Windows so ANGLE/FXC shader compilation never blocks the main process's
/// Raster thread and completes without artificial compile timeouts.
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
    int? Function()? availableMemoryMbProvider,
    int Function()? processorCountProvider,
    ShaderWarmupStateStore? stateStore,
    List<String> Function(
      VisualizerTier tier,
      Set<String> disabledScenePaths,
    )?
    assetsProvider,
  }) : _startProcess = startProcess ?? Process.start,
       _isAlreadyWarmed = isAlreadyWarmed,
       _executablePath = executablePath ?? (() => Platform.resolvedExecutable),
       _availableMemoryMbProvider =
           availableMemoryMbProvider ?? queryWindowsAvailableMemoryMb,
       _processorCountProvider =
           processorCountProvider ?? (() => Platform.numberOfProcessors),
       _stateStore = stateStore,
       _assetsProvider = assetsProvider ?? _defaultAssetsForTier;

  static List<String> _defaultAssetsForTier(
    VisualizerTier tier,
    Set<String> disabledScenePaths,
  ) => VisualizerShaderWarmup.shaderAssetsForTier(tier, disabledScenePaths);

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
    int? Function()? availableMemoryMbProvider,
    int Function()? processorCountProvider,
    ShaderWarmupStateStore? stateStore,
    List<String> Function(
      VisualizerTier tier,
      Set<String> disabledScenePaths,
    )?
    assetsProvider,
  }) => WindowsShaderWarmupProcess._(
    startProcess: startProcess,
    isAlreadyWarmed: isAlreadyWarmed,
    executablePath: executablePath ?? () => 'rune.exe',
    availableMemoryMbProvider: availableMemoryMbProvider ?? () => null,
    processorCountProvider: processorCountProvider ?? () => 2,
    stateStore: stateStore ?? _NoopWarmupStateStore(),
    assetsProvider: assetsProvider,
  );

  final Future<Process> Function(String executable, List<String> arguments)
  _startProcess;
  final Future<bool> Function({
    required VisualizerTier tier,
    required Set<String> disabledScenePaths,
    required String buildSignature,
  })?
  _isAlreadyWarmed;
  final String Function() _executablePath;
  final int? Function() _availableMemoryMbProvider;
  final int Function() _processorCountProvider;
  final ShaderWarmupStateStore? _stateStore;
  final List<String> Function(
    VisualizerTier tier,
    Set<String> disabledScenePaths,
  )
  _assetsProvider;

  /// Live unified progress across all active background warmup workers.
  final ValueNotifier<ShaderWarmupProgress> progress = ValueNotifier(
    const ShaderWarmupProgress(),
  );

  final Set<String> _completedAssets = <String>{};
  final Set<String> _failedAssets = <String>{};
  final List<String> _pendingQueue = <String>[];
  final List<_ActiveWorker> _activeWorkers = <_ActiveWorker>[];
  final List<_AssetWaiter> _waiters = <_AssetWaiter>[];

  String? _activeSignature;
  VisualizerTier? _activeTier;
  String? _activeBuildSignature;
  List<String> _sortedDisabled = const <String>[];
  String? _activeProfile;
  bool _running = false;
  int _generation = 0;
  int _totalAssets = 0;

  /// Whether a warmup session is currently active.
  bool get isRunning => _running;

  /// The build+tier signature of the active warmup session, if any.
  String? get activeSignature => _activeSignature;

  /// Shader assets confirmed compiled into `dxbc_cache` for the active build
  /// and tier.
  Set<String> get completedAssets => Set.unmodifiable(_completedAssets);

  /// Whether every asset in [assets] has finished compiling.
  bool areAssetsReady(Iterable<String> assets) {
    for (final asset in assets) {
      if (!_completedAssets.contains(asset)) return false;
    }
    return true;
  }

  /// Moves [assets] to the front of the pending worker queue so an actively
  /// opened scene compiles before unrelated scenes.
  void prioritizeAssets(Iterable<String> assets) {
    final requested = <String>[];
    final seen = <String>{};
    for (final asset in assets) {
      if (asset.isNotEmpty && seen.add(asset)) {
        requested.add(asset);
      }
    }
    if (requested.isEmpty) return;

    final inFlight = _activeWorkers.map((w) => w.asset).toSet();
    final toFront = <String>[];
    for (final asset in requested) {
      if (_completedAssets.contains(asset) || inFlight.contains(asset)) {
        continue;
      }
      final removed = _pendingQueue.remove(asset);
      if (removed || _running) {
        if (!removed) {
          _totalAssets += 1;
        }
        toFront.add(asset);
      }
    }
    if (toFront.isNotEmpty) {
      _pendingQueue.insertAll(0, toFront);
      if (_running) {
        _pumpQueue(_generation);
      }
    }
  }

  /// Completes as soon as every asset in [assets] finishes compiling (or fails
  /// / warmup stops so callers never hang indefinitely).
  Future<void> waitForAssets(Iterable<String> assets) {
    final target = assets.where((a) => a.isNotEmpty).toSet();
    if (target.isEmpty || areAssetsReady(target) || !_running) {
      return Future<void>.value();
    }
    final completer = Completer<void>();
    _waiters.add(_AssetWaiter(target, completer));
    _checkWaiters();
    return completer.future;
  }

  /// Starts memory-aware parallel `--warmup-shaders` workers for [tier] and
  /// [buildSignature] unless all shaders are already warmed or a matching
  /// session is already in flight.
  Future<void> start({
    required VisualizerTier tier,
    required Set<String> disabledScenePaths,
    required String buildSignature,
    String? profile,
  }) async {
    final signature = VisualizerShaderWarmup.signatureFor(buildSignature, tier);
    if (_running && _activeSignature == signature) {
      return;
    }

    if (_isAlreadyWarmed != null) {
      final alreadyWarmed = await _isAlreadyWarmed(
        tier: tier,
        disabledScenePaths: disabledScenePaths,
        buildSignature: buildSignature,
      );
      if (alreadyWarmed) return;
    }

    final allAssets = _assetsProvider(tier, disabledScenePaths);
    final persisted = await VisualizerShaderWarmup.readWarmedAssets(
      tier: tier,
      buildSignature: buildSignature,
      stateStore: _stateStore,
    );
    if (_running && _activeSignature == signature) {
      return;
    }

    if (persisted.complete || allAssets.every(persisted.assets.contains)) {
      _completedAssets
        ..clear()
        ..addAll(allAssets);
      _activeSignature = signature;
      _checkWaiters();
      return;
    }

    if (_running) {
      stop();
    }

    final generation = ++_generation;
    _running = true;
    _activeSignature = signature;
    _activeTier = tier;
    _activeBuildSignature = buildSignature;
    _activeProfile = profile;
    _sortedDisabled = disabledScenePaths
        .map((path) => path.trim())
        .where((path) => path.isNotEmpty)
        .toList()
      ..sort();

    _completedAssets
      ..clear()
      ..addAll(persisted.assets.where(allAssets.contains));
    _failedAssets.clear();

    final remaining = orderWarmupAssets(
      allAssets.where((asset) => !_completedAssets.contains(asset)),
    );
    _pendingQueue
      ..clear()
      ..addAll(remaining);
    _totalAssets = allAssets.length;

    if (_pendingQueue.isEmpty) {
      _running = false;
      progress.value = const ShaderWarmupProgress();
      _completeAllWaiters();
      return;
    }

    progress.value = ShaderWarmupProgress(
      running: true,
      completed: _completedAssets.length,
      total: _totalAssets,
      currentAsset: _pendingQueue.first,
    );

    _pumpQueue(generation);
  }

  void _pumpQueue(int generation) {
    if (_generation != generation || !_running) return;
    while (_pendingQueue.isNotEmpty) {
      // Always allow at least 1 worker; before spawning additional concurrent
      // workers, re-check real-time available physical RAM so concurrency
      // drops back to 1 if system memory tightens mid-warmup.
      if (_activeWorkers.isNotEmpty) {
        final allowed = computeWarmupConcurrency(
          availableMemoryMb: _availableMemoryMbProvider(),
          processorCount: _processorCountProvider(),
        );
        if (_activeWorkers.length >= allowed) {
          break;
        }
      }
      final asset = _pendingQueue.removeAt(0);
      final worker = _ActiveWorker(asset);
      _activeWorkers.add(worker);
      unawaited(_launchWorker(generation, worker));
    }

    if (_activeWorkers.isEmpty && _pendingQueue.isEmpty) {
      _finishRun(generation);
    }
  }

  Future<void> _launchWorker(int generation, _ActiveWorker worker) async {
    final tier = _activeTier;
    final buildSignature = _activeBuildSignature;
    if (tier == null || buildSignature == null || _generation != generation) {
      _activeWorkers.remove(worker);
      return;
    }

    final arguments = <String>[
      warmupShadersArgument,
      '$warmupParentPidArgument=$pid',
      warmupTierArgument,
      tier.storageValue,
      '$warmupAssetsArgument=${worker.asset}',
      if (_sortedDisabled.isNotEmpty)
        '$warmupDisabledScenesArgument=${_sortedDisabled.join(',')}',
      if (_activeProfile != null && _activeProfile!.isNotEmpty) ...[
        profileArgument,
        _activeProfile!,
      ],
    ];

    final Process process;
    try {
      process = await _startProcess(_executablePath(), arguments);
    } on Object catch (error) {
      warn$(
        'Could not launch background shader warmup worker for '
        '${worker.asset}: $error',
      );
      if (_generation == generation) {
        _activeWorkers.remove(worker);
        _failedAssets.add(worker.asset);
        _checkWaiters();
        _pumpQueue(generation);
      }
      return;
    }

    if (_generation != generation) {
      try {
        process.kill();
      } catch (_) {}
      return;
    }

    worker.process = process;
    worker.stdoutSub = process.stdout
        .transform(utf8.decoder)
        .transform(const LineSplitter())
        .listen(
          (line) => _handleWorkerLine(generation, worker, line),
          onError: (_) {},
          cancelOnError: false,
        );
    // Drain stderr so the worker never blocks on a full pipe buffer.
    worker.stderrSub = process.stderr.listen((_) {}, onError: (_) {});

    unawaited(
      process.exitCode
          .then((_) => _handleWorkerExit(generation, worker))
          .catchError((Object _) => _handleWorkerExit(generation, worker)),
    );
  }

  void _handleWorkerLine(int generation, _ActiveWorker worker, String line) {
    if (_generation != generation) return;
    final event = parseWarmupProgressLine(line);
    if (event == null) return;
    switch (event) {
      case WarmupProgressEvent(:final completed, :final asset):
        if (completed > worker.lastCompleted) {
          worker.lastCompleted = completed;
          final finishedAsset = asset.isNotEmpty ? asset : worker.asset;
          _recordAssetCompleted(finishedAsset);
        }
      case WarmupDoneEvent():
        break;
    }
  }

  void _recordAssetCompleted(String asset) {
    final added = _completedAssets.add(asset);
    progress.value = ShaderWarmupProgress(
      running: _running,
      completed: _completedAssets.length.clamp(0, _totalAssets),
      total: _totalAssets,
      currentAsset: asset,
    );
    if (added) {
      final tier = _activeTier;
      final buildSignature = _activeBuildSignature;
      if (tier != null && buildSignature != null) {
        unawaited(
          VisualizerShaderWarmup.markAssetsWarmed(
            tier: tier,
            buildSignature: buildSignature,
            assets: <String>[asset],
            stateStore: _stateStore,
          ),
        );
      }
    }
    _checkWaiters();
  }

  void _handleWorkerExit(int generation, _ActiveWorker worker) {
    if (_generation != generation) return;
    worker.cleanup();
    _activeWorkers.remove(worker);
    if (!_completedAssets.contains(worker.asset)) {
      _failedAssets.add(worker.asset);
    }
    _checkWaiters();
    if (_pendingQueue.isNotEmpty) {
      _pumpQueue(generation);
    } else if (_activeWorkers.isEmpty) {
      _finishRun(generation);
    }
  }

  void _finishRun(int generation) {
    if (_generation != generation) return;
    _running = false;
    _activeTier = null;
    _activeBuildSignature = null;
    _activeProfile = null;
    _sortedDisabled = const <String>[];
    if (progress.value.running) {
      progress.value = const ShaderWarmupProgress();
    }
    _completeAllWaiters();
  }

  void _checkWaiters() {
    if (_waiters.isEmpty) return;
    final done = <_AssetWaiter>[];
    for (final waiter in _waiters) {
      final resolved = waiter.assets.every(
        (asset) =>
            _completedAssets.contains(asset) || _failedAssets.contains(asset),
      );
      if (resolved) {
        done.add(waiter);
      }
    }
    for (final waiter in done) {
      _waiters.remove(waiter);
      if (!waiter.completer.isCompleted) {
        waiter.completer.complete();
      }
    }
  }

  void _completeAllWaiters() {
    if (_waiters.isEmpty) return;
    final pending = List<_AssetWaiter>.from(_waiters);
    _waiters.clear();
    for (final waiter in pending) {
      if (!waiter.completer.isCompleted) {
        waiter.completer.complete();
      }
    }
  }

  /// Terminates all active warmup worker subprocesses and resets coordinator
  /// state.
  void stop() {
    _generation += 1;
    _running = false;
    _activeSignature = null;
    _activeTier = null;
    _activeBuildSignature = null;
    _activeProfile = null;
    _sortedDisabled = const <String>[];
    _pendingQueue.clear();
    final workers = List<_ActiveWorker>.from(_activeWorkers);
    _activeWorkers.clear();
    for (final worker in workers) {
      worker.cleanup(kill: true);
    }
    if (progress.value.running) {
      progress.value = const ShaderWarmupProgress();
    }
    _completeAllWaiters();
  }

  /// Alias for [stop] preserved for existing callers.
  void cancel() => stop();
}

class _NoopWarmupStateStore implements ShaderWarmupStateStore {
  @override
  Future<String?> readRaw() async => null;

  @override
  Future<void> writeRaw(String value) async {}
}
