import 'dart:async';
import 'dart:ui' as ui;

import 'package:flutter/foundation.dart';

import '../../bindings/bindings.dart';

/// The commands and the state of a [VisualizerSurface] for the widgets around
/// it, such as a context menu and keyboard shortcuts. The commands do nothing
/// while no surface is attached.
class VisualizerController {
  bool _attached = false;
  bool _disposed = false;

  /// Whether [dispose] has been called on this controller.
  bool get isDisposed => _disposed;

  /// A problem of the visualizer, set by the surface (the texture could not be
  /// set up, a scene failed); null while there is none.
  final ValueNotifier<String?> problem = ValueNotifier(null);

  /// The path of the scene on screen, from the status; null before the
  /// visualizer runs.
  final ValueNotifier<String?> scenePath = ValueNotifier(null);

  /// The name of the scene on screen, from the status; null while
  /// [scenePath] is.
  final ValueNotifier<String?> sceneName = ValueNotifier(null);

  /// The latest rendered visualizer frame, or null while there is none.
  /// Widgets displaying the same output elsewhere (such as [LabScenePreview])
  /// render this image with `RawImage` when populated (e.g. in tests).
  final ValueNotifier<ui.Image?> previewImage = ValueNotifier(null);

  /// The active Flutter texture id for native GL scenes, or `null` when Cover
  /// Wall or a CPU pixel-art scene is active.
  final ValueNotifier<int?> nativeTextureId = ValueNotifier<int?>(null);

  /// Monotonically incremented each time the CPU pixel-surface renderer
  /// prepares a new snapshot for direct `CustomPaint` rendering.
  final ValueNotifier<int> frameTick = ValueNotifier(0);

  /// Direct canvas painter callback supplied by the active [VisualizerSurface].
  void Function(ui.Canvas canvas, ui.Size size, {bool preview})? livePainter;

  /// The width over the height of the picture in [previewImage].
  final ValueNotifier<double> textureAspect = ValueNotifier(16 / 9);

  /// Whether the page waits in the dark for the scene the visualizer begins
  /// with, rather than showing the cover wall until it comes: from when a
  /// surface attaches to resume a scene until a scene shows, a problem comes or
  /// [waitLimit] has passed.
  final ValueNotifier<bool> waiting = ValueNotifier(false);

  /// How long the page waits for the first scene before it shows the cover
  /// wall, for a visualizer that is slow to start or does not.
  static const waitLimit = Duration(seconds: 2);

  Timer? _waitTimer;

  /// A new surface starts with a new render thread, so the old state is gone.
  /// [resumesScene] tells that the visualizer resumes a scene other than the
  /// cover wall, which the page then waits for.
  void attach({bool resumesScene = false}) {
    if (_disposed) return;
    _attached = true;
    problem.value = null;
    scenePath.value = null;
    sceneName.value = null;
    previewImage.value = null;
    nativeTextureId.value = null;
    frameTick.value = 0;
    livePainter = null;
    _waitTimer?.cancel();
    waiting.value = resumesScene;
    if (resumesScene) _waitTimer = Timer(waitLimit, stopWaiting);
  }

  /// A scene showed or a problem came: the page waits no longer.
  void stopWaiting() {
    _waitTimer?.cancel();
    _waitTimer = null;
    if (!_disposed) {
      waiting.value = false;
    }
  }

  void detach() {
    _attached = false;
    livePainter = null;
    if (!_disposed) {
      frameTick.value = 0;
    }
    stopWaiting();
  }

  void dispose() {
    if (_disposed) return;
    _disposed = true;
    _attached = false;
    livePainter = null;
    _waitTimer?.cancel();
    _waitTimer = null;
    problem.dispose();
    scenePath.dispose();
    sceneName.dispose();
    previewImage.dispose();
    nativeTextureId.dispose();
    frameTick.dispose();
    textureAspect.dispose();
    waiting.dispose();
  }

  void next() {
    if (!_attached) return;
    NextVisualizerPresetRequest().sendSignalToRust();
  }

  void previous() {
    if (!_attached) return;
    PreviousVisualizerPresetRequest().sendSignalToRust();
  }

  void random() {
    if (!_attached) return;
    RandomVisualizerPresetRequest().sendSignalToRust();
  }

  void loadPreset(String path) {
    if (!_attached) return;
    LoadVisualizerPresetRequest(path: path).sendSignalToRust();
  }
}
