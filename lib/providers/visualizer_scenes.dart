import 'dart:async';

import 'package:flutter/foundation.dart';

import '../bindings/bindings.dart';
import '../constants/configurations.dart';
import '../constants/settings_manager.dart';
import '../utils/rune_log.dart';
import '../utils/visualizer_supported.dart';
import '../utils/api/request_failure.dart';

/// The cover art wall as a scene. Rust lists it with the others and draws
/// nothing while it is the scene on screen; the app shows the wall instead.
const kCoverWallScenePath = 'app:cover-wall';

/// A scene of the visualizer, with whether it may be picked.
@immutable
class VisualizerScene {
  const VisualizerScene({
    required this.path,
    required this.name,
    required this.group,
    required this.builtin,
    required this.enabled,
    required this.inputs,
  });

  final String path;
  final String name;
  final String group;
  final bool builtin;
  final bool enabled;
  final VisualizerSceneInputs inputs;

  bool get isCoverWall => path == kCoverWallScenePath;

  VisualizerScene copyWith({bool? enabled, VisualizerSceneInputs? inputs}) =>
      VisualizerScene(
        path: path,
        name: name,
        group: group,
        builtin: builtin,
        enabled: enabled ?? this.enabled,
        inputs: inputs ?? this.inputs,
      );
}

/// Where the order and the unchecked scenes are kept between runs.
abstract class VisualizerSceneStore {
  Future<List<String>?> loadOrder();
  Future<List<String>?> loadDisabled();
  Future<void> save(List<String> order, List<String> disabled);
}

class _SettingsSceneStore implements VisualizerSceneStore {
  Future<List<String>?> _paths(String key) async {
    final saved = await $settingsManager.getValue<List>(key);
    if (saved == null) return null;
    return [
      for (final path in saved)
        if (path is String) path,
    ];
  }

  @override
  Future<List<String>?> loadOrder() => _paths(kVisualizerScenesKey);

  @override
  Future<List<String>?> loadDisabled() => _paths(kVisualizerDisabledScenesKey);

  @override
  Future<void> save(List<String> order, List<String> disabled) async {
    await $settingsManager.setValue(kVisualizerScenesKey, order);
    await $settingsManager.setValue(kVisualizerDisabledScenesKey, disabled);
  }
}

/// How City Craft shows the lyrics of the song that plays.
enum CityLyrics {
  /// As light on the ground along the streets.
  projected,

  /// As letters that stand along the streets.
  standing,
}

/// The scenes of the visualizer in the order the user arranged them, which
/// "next" goes through, and which of them are checked. The scenes come from Rust; the
/// rest is saved in the settings.
class VisualizerScenesProvider extends ChangeNotifier {
  List<VisualizerScene> _scenes = const [];
  // The saved order and unchecked scenes, also of scenes that are not listed
  // now (a scan that failed, or one that has not run yet): they keep their
  // place and their check until they are deleted.
  List<String> _order = const [];
  Set<String> _disabled = const {};

  /// Paths of scenes the user has disabled (e.g. `builtin:CRT Wall`).
  Set<String> get disabledScenePaths => Set.unmodifiable(_disabled);
  bool _log = false;
  CityLyrics _cityLyrics = CityLyrics.projected;
  bool _behindLyrics = false;
  String? _lastScene;
  String? _pendingScene;
  bool? _gpu;
  bool _prefsLoaded = false;
  bool _initialRefreshTimedOut = false;
  bool _loaded = false;
  bool _sceneShowing = false;
  VisualizerInputs _inputs = VisualizerInputs.none;
  // What the current source gives as Rust last pushed it, null until it did.
  VisualizerInputs? _sourceInputs;
  Future<void>? _refreshing;
  bool _refreshAgain = false;
  Future<void> _applying = Future.value();
  final _firstList = Completer<void>();
  final VisualizerSceneStore _store;
  final void Function(SetVisualizerScenesRequest request) _sendScenes;
  StreamSubscription<VisualizerScenesChanged>? _scenesChanged;
  StreamSubscription<VisualizerInputsChanged>? _inputsChanged;

  VisualizerScenesProvider()
    : _store = _SettingsSceneStore(),
      _sendScenes = _sendScenesToRust {
    // What Rust pushed before this provider existed counts as well.
    final pushed = VisualizerInputsChanged.latestRustSignal?.message.inputs;
    if (pushed != null) {
      _sourceInputs = pushed;
      _inputs = pushed;
    }
    _listenToInputs(
      VisualizerInputsChanged.rustSignalStream.map((event) => event.message),
    );
    if (isVisualizerSupported) {
      _listen(
        VisualizerScenesChanged.rustSignalStream.map((event) => event.message),
      );
      _load();
    }
  }

  /// A provider that only listens to [scenesChanged] and [inputsChanged], with
  /// its own store and without Rust, the settings or the scene folder.
  @visibleForTesting
  VisualizerScenesProvider.listening({
    required Stream<VisualizerScenesChanged> scenesChanged,
    required VisualizerSceneStore store,
    required void Function(SetVisualizerScenesRequest request) sendScenes,
    Stream<VisualizerInputsChanged>? inputsChanged,
  }) : _store = store,
       _sendScenes = sendScenes {
    _listen(scenesChanged);
    if (inputsChanged != null) _listenToInputs(inputsChanged);
  }

  static void _sendScenesToRust(SetVisualizerScenesRequest request) =>
      request.sendSignalToRust();

  /// Whether the first list of scenes has arrived.
  @visibleForTesting
  bool get loaded => _loaded;

  /// Rust sends the list when it is ready and whenever it changes.
  void _listen(Stream<VisualizerScenesChanged> scenesChanged) {
    _scenesChanged = scenesChanged.listen((event) => _apply(event.presets));
  }

  /// Rust sends what the source gives whenever that changes, as when a
  /// jukebox's visualizer feed drops or returns: the scenes follow it also
  /// while no visualizer runs to be asked.
  void _listenToInputs(Stream<VisualizerInputsChanged> inputsChanged) {
    _inputsChanged = inputsChanged.listen((event) {
      _sourceInputs = event.inputs;
      _inputs = event.inputs;
      notifyListeners();
    });
  }

  @visibleForTesting
  VisualizerScenesProvider.forTest({
    required List<VisualizerScene> scenes,
    bool gpu = true,
  }) : _scenes = scenes,
       _gpu = gpu,
       _loaded = true,
       _store = _SettingsSceneStore(),
       _sendScenes = _sendScenesToRust;

  List<VisualizerScene> get scenes => _scenes
      .where(
        (scene) =>
            sceneSupportsVisualizerInputs(scene.inputs, _inputs) &&
            (_inputs != VisualizerInputs.spectrumOnly || !scene.isCoverWall),
      )
      .toList();

  /// The scenes the settings list, in the order the user arranged them: those
  /// the source can feed now, as [scenes], or every scene while it gives no
  /// audio at all, as with a track that a platform host plays. No scene could
  /// run then, and the list would be empty.
  List<VisualizerScene> get arrangedScenes =>
      _inputs == VisualizerInputs.none ? List.unmodifiable(_scenes) : scenes;

  VisualizerInputs get inputs => _inputs;

  /// What the visualizer reports when asked, at its start or while it runs.
  /// Once Rust has pushed what the source gives, the push decides: a report
  /// asked for before a change may arrive after it.
  void setInputs(VisualizerInputs inputs) {
    if (_sourceInputs != null || _inputs == inputs) return;
    _inputs = inputs;
    notifyListeners();
  }

  @visibleForTesting
  void applySupport(VisualizerSupportResponse support) {
    switch (support.support) {
      case VisualizerSupportSupported():
        _gpu = true;
      case VisualizerSupportUnsupported():
        _gpu = false;
    }
    setInputs(support.inputs);
    notifyListeners();
  }

  @visibleForTesting
  void setLoadingStateForTest({
    bool? prefsLoaded,
    bool? initialRefreshTimedOut,
    bool? loaded,
    String? lastScene,
    bool clearLastScene = false,
    Set<String>? disabled,
    bool? gpu,
  }) {
    if (prefsLoaded != null) _prefsLoaded = prefsLoaded;
    if (initialRefreshTimedOut != null) {
      _initialRefreshTimedOut = initialRefreshTimedOut;
    }
    if (loaded != null) _loaded = loaded;
    if (clearLastScene) {
      _lastScene = null;
    } else if (lastScene != null) {
      _lastScene = lastScene;
    }
    if (disabled != null) _disabled = disabled;
    if (gpu != null) _gpu = gpu;
    notifyListeners();
  }

  /// Whether the cover wall page runs the visualizer: some checked scene is
  /// not the cover wall. With only the cover wall checked the page shows the
  /// plain wall and the visualizer never starts. False until the scenes are
  /// loaded.
  bool get showVisualizer =>
      isVisualizerSupported &&
      _loaded &&
      _gpu == true &&
      scenes.any((scene) => scene.enabled && !scene.isCoverWall);

  /// Whether this machine has a GPU for the scenes: null until Rust has
  /// looked. Without one (no GPU, or only a software renderer that would draw
  /// on the CPU) the visualizer stays out of sight: the cover wall shows, and
  /// the settings leave its scenes out.
  bool? get gpu => _gpu;

  /// Whether the visualizer's diagnostics go to the Log page (its errors
  /// always do).
  bool get log => _log;

  /// Whether the initial destination (visualizer scene vs. cover wall) is not
  /// yet known, so the cover wall stays hidden to avoid flashing before the
  /// resumed scene arrives.
  ///
  /// Returns false when the visualizer is unsupported, when no GPU is
  /// available, when the initial refresh timed out waiting for a library to
  /// open, when preferences indicate cover wall / no prior scene with cover
  /// wall not disabled, or once the scene list is loaded and Cover Wall is
  /// already the destination.
  bool get isLoading {
    if (!isVisualizerSupported) return false;
    if (_gpu == false) return false;
    if (!_loaded) {
      if (_initialRefreshTimedOut) return false;
      if (_prefsLoaded &&
          (_lastScene == null || _lastScene == kCoverWallScenePath) &&
          !_disabled.contains(kCoverWallScenePath)) {
        return false;
      }
      return true;
    }
    if (_gpu != null) return false;
    final hasEnabledNonWall = _scenes.any(
      (scene) =>
          scene.enabled &&
          !scene.isCoverWall &&
          (_inputs == VisualizerInputs.none ||
              sceneSupportsVisualizerInputs(scene.inputs, _inputs)),
    );
    if (!hasEnabledNonWall) return false;
    return expectedResumeScene != kCoverWallScenePath;
  }

  /// The scene the visualizer is expected to start with, mirroring Rust's
  /// `PresetList::resume()`.
  String? get expectedResumeScene => resolveExpectedResumeScene(
    scenes: _scenes,
    order: _order.isNotEmpty ? _order : _scenes.map((s) => s.path).toList(),
    lastScene: _lastScene,
    inputs: _inputs,
  );

  /// Whether the scene the visualizer resumes is one other than the cover
  /// wall, as far as the app knows.
  bool get resumesScene {
    final expected = expectedResumeScene;
    return expected != null && expected != kCoverWallScenePath;
  }

  /// The path of the scene on screen, kept so that the visualizer resumes it
  /// after a restart (within a run, Rust remembers it).
  void setLastScene(String path) {
    if (path == _lastScene) return;
    final resumed = resumesScene;
    _lastScene = path;
    if (path == kCoverWallScenePath) {
      _clearPendingScene();
    } else {
      // Mark the scene as initializing until it draws its first frame, so a
      // hang or crash during its first compile is caught on the next launch.
      _pendingScene = path;
      $settingsManager.setValue(kVisualizerScenePendingKey, path);
    }
    $settingsManager.setValue(kVisualizerLastSceneKey, path);
    if (resumesScene != resumed) notifyListeners();
  }

  /// Marks [path] as actively compiling/initializing so that if the raster
  /// thread hangs or crashes before its first frame draws, the next launch
  /// falls back to the cover wall.
  void markScenePending(String path) {
    if (path.isEmpty || path == kCoverWallScenePath) return;
    if (_pendingScene == path) return;
    _pendingScene = path;
    $settingsManager.setValue(kVisualizerScenePendingKey, path);
  }

  /// Called when the scene at [path] has drawn a frame: it initialized safely,
  /// so the next launch may resume it again.
  void markSceneRendered(String path) {
    if (_pendingScene == path) _clearPendingScene();
  }

  void _clearPendingScene() {
    _pendingScene = null;
    $settingsManager.removeValue<String>(kVisualizerScenePendingKey);
  }

  /// How City Craft shows the lyrics.
  CityLyrics get cityLyrics => _cityLyrics;

  /// Changes how City Craft shows the lyrics, and remembers it.
  void setCityLyrics(CityLyrics cityLyrics) {
    if (cityLyrics == _cityLyrics) return;
    _cityLyrics = cityLyrics;
    $settingsManager.setValue(kVisualizerCityLyricsKey, cityLyrics.name);
    notifyListeners();
  }

  /// The path of the scene that was on screen last; null before the first.
  String? get lastScene => _lastScene;

  /// Whether the user wants the scene behind the lyrics as well.
  bool get behindLyrics => _behindLyrics;

  /// Shows the scene behind the lyrics or not, and remembers it.
  void setBehindLyrics(bool behindLyrics) {
    if (behindLyrics == _behindLyrics) return;
    _behindLyrics = behindLyrics;
    $settingsManager.setValue(kVisualizerBehindLyricsKey, behindLyrics);
    notifyListeners();
  }

  void setLog(bool log) {
    if (log == _log) return;
    _log = log;
    $settingsManager.setValue(kVisualizerLogKey, log);
    notifyListeners();
    SetVisualizerLogRequest(enabled: log).sendSignalToRust();
  }

  /// Whether a scene other than the cover wall is on screen. Set by the
  /// visualizer surface; scenes draw on black.
  bool get sceneShowing => _sceneShowing;
  set sceneShowing(bool value) {
    if (value == _sceneShowing) return;
    _sceneShowing = value;
    notifyListeners();
  }

  Future<void> _load() async {
    try {
      _log = await $settingsManager.getValue<bool>(kVisualizerLogKey) ?? false;
      final cityLyrics = await $settingsManager.getValue<String>(
        kVisualizerCityLyricsKey,
      );
      _cityLyrics = CityLyrics.values.asNameMap()[cityLyrics] ?? _cityLyrics;
      _behindLyrics =
          await $settingsManager.getValue<bool>(kVisualizerBehindLyricsKey) ??
          false;
      _lastScene = await $settingsManager.getValue<String>(
        kVisualizerLastSceneKey,
      );
      final pending = await $settingsManager.getValue<String>(
        kVisualizerScenePendingKey,
      );
      final resume = resolveResumeScene(
        lastScene: _lastScene,
        pendingScene: pending,
      );
      if (resume != _lastScene) {
        _lastScene = resume;
        await $settingsManager.setValue(
          kVisualizerLastSceneKey,
          resume ?? kCoverWallScenePath,
        );
      }
      if (pending != null) {
        _pendingScene = null;
        await $settingsManager.removeValue<String>(kVisualizerScenePendingKey);
      }
      final storedDisabled = await _store.loadDisabled();
      if (storedDisabled != null && !_loaded) {
        _disabled = storedDisabled.toSet();
      }
      _prefsLoaded = true;
      notifyListeners();
      // Rust answers once the library is open, which can take a while (or
      // wait for the user to pick one); until then the cover wall page shows
      // the plain wall. Signals sent before that wait for it. Rust sends the
      // list when it is ready; asking once covers a list that already is.
      SetVisualizerLogRequest(enabled: _log).sendSignalToRust();
      await refresh();
      if (!_loaded) {
        // refresh() timed out (e.g. no library is open yet); stop blocking the
        // Cover Wall behind a blank screen while waiting indefinitely for the
        // first scene list.
        _initialRefreshTimedOut = true;
        notifyListeners();
      }
      await _firstList.future;
      await _probeGpu();
    } catch (e) {
      error$('Failed to load the visualizer scenes: $e');
      _prefsLoaded = true;
      _initialRefreshTimedOut = false;
      _loaded = true;
      _gpu ??= false;
      notifyListeners();
    }
  }

  Future<void> _probeGpu() async {
    // Looking for a GPU can take a few seconds the first time.
    try {
      final support = (await awaitResponse(
        'VisualizerSupportRequest',
        VisualizerSupportResponse.rustSignalStream,
        timeout: const Duration(seconds: 20),
        responseCallId: (response) => response.message.callId?.toInt(),
        send: (callId) =>
            VisualizerSupportRequest(callId: callId).sendSignalToRust(),
      )).message;
      applySupport(support);
    } on TimeoutException {
      _gpu = false;
    } catch (e) {
      error$('Failed to probe visualizer GPU support: $e');
      _gpu = false;
    }
    notifyListeners();
  }

  /// Asks Rust for the scenes and reconciles them with the saved order and
  /// unchecked scenes. Scenes seen for the first time (all of them on the
  /// first run, then new built-in and imported scenes) are checked, at the end
  /// of the order; on the first run the cover wall comes first. Some scene
  /// always stays checked: the cover wall if there is none. Calls that overlap
  /// share one run after the current one.
  Future<void> refresh() {
    final running = _refreshing;
    if (running != null) {
      _refreshAgain = true;
      return running;
    }
    return _refreshing = _runRefresh();
  }

  Future<void> _runRefresh() async {
    try {
      while (true) {
        await _refreshOnce();
        if (!_refreshAgain) break;
        _refreshAgain = false;
      }
    } finally {
      _refreshing = null;
    }
  }

  Future<void> _refreshOnce() async {
    final List<VisualizerPresetEntry> listed;
    try {
      listed = (await awaitResponse(
        'ListVisualizerPresetsRequest',
        ListVisualizerPresetsResponse.rustSignalStream,
        timeout: const Duration(seconds: 2),
        responseCallId: (response) => response.message.callId?.toInt(),
        send: (callId) =>
            ListVisualizerPresetsRequest(callId: callId).sendSignalToRust(),
      )).message.presets;
    } on TimeoutException {
      return;
    }

    await _apply(listed);
  }

  /// Applies a list of scenes, one at a time in the order they arrive.
  Future<void> _apply(List<VisualizerPresetEntry> listed) =>
      _applying = _applying.then((_) => _applyListed(listed));

  Future<void> _applyListed(List<VisualizerPresetEntry> listed) async {
    // The settings are read once; after that the lists here are newer.
    final storedOrder = _loaded ? _order : await _store.loadOrder();
    final storedDisabled = _loaded ? _disabled : await _store.loadDisabled();
    final byPath = {for (final entry in listed) entry.path: entry};
    final (order, disabled) = reconcileScenes(
      listed: listed.map((entry) => entry.path).toList(),
      storedOrder: storedOrder,
      storedDisabled: storedDisabled,
    );

    _order = order;
    _disabled = disabled;
    _scenes = [
      for (final path in order)
        if (byPath[path] case final entry?)
          VisualizerScene(
            path: path,
            name: entry.name,
            group: entry.group,
            builtin: entry.builtin,
            enabled: !disabled.contains(path),
            inputs: entry.inputs,
          ),
    ];
    _loaded = true;
    _initialRefreshTimedOut = false;
    if (!_firstList.isCompleted) _firstList.complete();
    await _save();
    notifyListeners();
    _sendChoice();
  }

  @override
  void dispose() {
    _scenesChanged?.cancel();
    _inputsChanged?.cancel();
    super.dispose();
  }

  Future<void> _save() => _store.save(_order, _disabled.toList());

  void _sendChoice() {
    _sendScenes(
      SetVisualizerScenesRequest(
        order: _order,
        disabled: _disabled.toList(),
        last: _lastScene,
      ),
    );
  }

  /// Moves a scene, with the semantics of `ReorderableList.onReorderItem`.
  ///
  /// The list on screen is [arrangedScenes], which may leave out the scenes
  /// the current input cannot run, so the indexes are of it. [placeArranged]
  /// puts the new visible order back among the hidden scenes, which keep
  /// their places.
  void reorder(int oldIndex, int newIndex) {
    final shown = arrangedScenes;
    if (oldIndex < 0 ||
        oldIndex >= shown.length ||
        newIndex < 0 ||
        newIndex >= shown.length) {
      return;
    }
    final arranged = [...shown];
    arranged.insert(newIndex, arranged.removeAt(oldIndex));
    _order = placeArranged(
      _order,
      arranged.map((scene) => scene.path).toList(),
    );
    final byPath = {for (final scene in _scenes) scene.path: scene};
    _scenes = [
      for (final path in _order)
        if (byPath[path] case final scene?) scene,
    ];
    _save();
    notifyListeners();
    _sendChoice();
  }

  /// Checks or unchecks a scene. The last checked scene cannot be unchecked.
  void setEnabled(String path, bool enabled) {
    final index = _scenes.indexWhere((scene) => scene.path == path);
    if (index < 0 || _scenes[index].enabled == enabled) return;
    if (!enabled && _scenes.where((scene) => scene.enabled).length <= 1) {
      return;
    }
    final scenes = [..._scenes];
    scenes[index] = scenes[index].copyWith(enabled: enabled);
    _scenes = scenes;
    _disabled = enabled ? ({..._disabled}..remove(path)) : {..._disabled, path};
    _save();
    notifyListeners();
    _sendChoice();
  }
}

bool sceneSupportsVisualizerInputs(
  VisualizerSceneInputs needs,
  VisualizerInputs available,
) => switch (available) {
  VisualizerInputs.none => false,
  VisualizerInputs.spectrumOnly => needs == VisualizerSceneInputs.spectrum,
  VisualizerInputs.full => true,
};

bool _presetSupportsInputs(VisualizerScene scene, VisualizerInputs inputs) =>
    scene.isCoverWall || sceneSupportsVisualizerInputs(scene.inputs, inputs);

/// Predicts which scene the visualizer will start with, mirroring Rust's
/// `PresetList::resume()` (`visualizer/src/presets.rs`). When [scenes] is
/// empty (for example before the first scene list arrives), falls back to
/// [lastScene].
String? resolveExpectedResumeScene({
  required List<VisualizerScene> scenes,
  required List<String> order,
  required String? lastScene,
  VisualizerInputs inputs = VisualizerInputs.full,
}) {
  if (scenes.isEmpty) return lastScene;

  final byPath = {for (final scene in scenes) scene.path: scene};

  final allDisabled = scenes.every((s) => !s.enabled);
  bool isEnabled(VisualizerScene s) => s.enabled || allDisabled;

  // Mirror Rust's `PresetList::supports()` + `is_enabled()` + `contains()`:
  // Cover Wall is supported under every input mode (including spectrumOnly and
  // none).
  if (lastScene != null) {
    final last = byPath[lastScene];
    if (last != null &&
        isEnabled(last) &&
        _presetSupportsInputs(last, inputs)) {
      return lastScene;
    }
  }

  // Mirror Rust's `PresetList::ordered()`: only entries currently present in
  // [scenes], sorted by their index in [order].
  final orderIndex = <String, int>{};
  for (var i = 0; i < order.length; i++) {
    orderIndex.putIfAbsent(order[i], () => i);
  }
  final ordered = [...scenes]
    ..sort((a, b) {
      final ia = orderIndex[a.path] ?? order.length;
      final ib = orderIndex[b.path] ?? order.length;
      return ia.compareTo(ib);
    });

  if (lastScene == null) {
    for (final entry in ordered) {
      if (isEnabled(entry) && _presetSupportsInputs(entry, inputs)) {
        return entry.path;
      }
    }
    return null;
  }

  // Mirror Rust's `PresetList::choices()` used by `PresetList::after()`:
  // enabled scenes (or every scene when all are off), then filtered by source
  // inputs (choices() excludes Cover Wall under spectrumOnly and excludes
  // every scene under none).
  final enabled = scenes.where((scene) => scene.enabled).toList();
  final base = enabled.isEmpty ? scenes : enabled;
  final choices = base.where((entry) {
    return switch (inputs) {
      VisualizerInputs.none => false,
      VisualizerInputs.spectrumOnly =>
        !entry.isCoverWall && entry.inputs == VisualizerSceneInputs.spectrum,
      VisualizerInputs.full => true,
    };
  }).toSet();

  // Mirror Rust's `PresetList::after()`: look up `lastScene` in the filtered
  // `ordered` list (so a deleted `lastScene` absent from [scenes] starts at 0).
  final lastIndex = ordered.indexWhere((entry) => entry.path == lastScene);
  final start = lastIndex >= 0 ? lastIndex + 1 : 0;
  for (var step = 0; step < ordered.length; step++) {
    final candidate = ordered[(start + step) % ordered.length];
    if (choices.contains(candidate)) return candidate.path;
  }
  return null;
}

/// The scene the visualizer resumes on startup. [pendingScene] is the scene the
/// previous run selected but that never drew its first frame: it hung or crashed
/// during its first shader compile. When it is the same as [lastScene], resuming
/// it would hang again, so fall back to the cover wall. Otherwise resume the last
/// scene unchanged.
String? resolveResumeScene({
  required String? lastScene,
  required String? pendingScene,
}) {
  if (lastScene == null) return null;
  if (pendingScene != null &&
      pendingScene == lastScene &&
      lastScene != kCoverWallScenePath) {
    return kCoverWallScenePath;
  }
  return lastScene;
}

/// The order of the scenes and the unchecked ones, from what was saved
/// (`storedOrder` is null on the first run) and the scenes Rust lists now.
/// Saved scenes that are not listed keep their place and their check; listed
/// ones seen for the first time are checked, at the end, the cover wall first
/// on the first run. Some listed scene always stays checked: the cover wall,
/// or else the first in the order.
(List<String>, Set<String>) reconcileScenes({
  required List<String> listed,
  required Iterable<String>? storedOrder,
  required Iterable<String>? storedDisabled,
}) {
  final order = <String>[];
  void add(String path) {
    if (!order.contains(path)) order.add(path);
  }

  if (storedOrder == null && listed.contains(kCoverWallScenePath)) {
    add(kCoverWallScenePath);
  }
  storedOrder?.forEach(add);
  listed.forEach(add);
  final disabled = {...?storedDisabled};
  if (listed.isNotEmpty && listed.every(disabled.contains)) {
    disabled.remove(
      listed.contains(kCoverWallScenePath)
          ? kCoverWallScenePath
          : order.firstWhere(listed.contains),
    );
  }
  return (order, disabled);
}

/// `order` with the scenes of `arranged` in their new order, in the places
/// they had: a scene that is not in `arranged` (not listed now) keeps its
/// place among them.
List<String> placeArranged(List<String> order, List<String> arranged) {
  final listed = arranged.toSet();
  final next = arranged.iterator;
  return [
    for (final path in order)
      if (listed.contains(path) && next.moveNext()) next.current else path,
  ];
}
