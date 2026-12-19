import 'dart:async';

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/scheduler.dart';
import 'package:rune_gl_texture/rune_gl_texture.dart';

import '../../../widgets/navigation_bar/page_content_frame.dart';

import 'tvos_probe_channel.dart';
import 'tvos_probes_gate.dart';

enum _ProbeKind {
  /// A CPU-drawn texture, with neither OpenGL nor the Rust renderer.
  debugTexture,

  /// The real texture plugin drawing fixed clears instead of calling Rust.
  clear,

  /// The real texture plugin and Rust renderer, fed generated inputs.
  scene,
}

class _ProbeMode {
  const _ProbeMode(
    this.label,
    this.kind, {
    this.sceneId = '',
    this.tier = 2,
    this.sizes = _glSizes,
  });

  final String label;
  final _ProbeKind kind;
  final String sceneId;
  final int tier;

  /// The texture size the mode starts with, and the one Resize changes to.
  final List<(int, int)> sizes;
}

// The debug texture's widths are not multiples of 16, so that a row of its
// buffer is longer than its pixels and the padding has to be skipped.
const _debugSizes = [(642, 360), (962, 540)];
const _glSizes = [(640, 360), (960, 540)];

// The Simulator renders with a software rasteriser, which takes over a minute
// for one 640x360 frame of the heavy scenes.
const _heavySceneSizes = [(320, 180), (480, 270)];

const _modes = [
  _ProbeMode('P1 texture', _ProbeKind.debugTexture, sizes: _debugSizes),
  _ProbeMode('P2a clear', _ProbeKind.clear, sceneId: '__tvos_probe_clear__'),
  _ProbeMode(
    'P2b no readback',
    _ProbeKind.clear,
    sceneId: '__tvos_probe_clear_no_readback__',
  ),
  _ProbeMode('P3 validation', _ProbeKind.scene, sceneId: 'validation'),
  _ProbeMode(
    'P3 torii_sea',
    _ProbeKind.scene,
    sceneId: 'torii_sea',
    sizes: _heavySceneSizes,
  ),
  _ProbeMode(
    'P3 torii_sea T0',
    _ProbeKind.scene,
    sceneId: 'torii_sea',
    tier: 0,
    sizes: _heavySceneSizes,
  ),
  _ProbeMode(
    'P3 crt_wall',
    _ProbeKind.scene,
    sceneId: 'crt_wall',
    sizes: _heavySceneSizes,
  ),
];

const _statusEveryFrames = 30;

/// One started mode and what it holds on the native side.
class _ProbeRun {
  _ProbeRun(this.mode);

  final _ProbeMode mode;
  int? textureId;
  RuneGlTextureController? controller;

  /// The token the hub handed out with the first inputs of the run, or 0
  /// while it has published none. Only this token removes them.
  int inputsSession = 0;

  int sizeIndex = 0;
  int variant = 0;
  bool frozen = false;
  int frameIndex = 0;
  int generation = 0;
  bool frameInFlight = false;

  /// Set as soon as the run is given up, before anything of it is released.
  /// Work still in flight for it then makes no further native call and shows
  /// nothing.
  bool ended = false;
  bool released = false;
}

/// Shows the textures of the tvOS visualizer feasibility probes, one at a
/// time, without going through the visualizer the product ships.
///
/// It builds nothing and calls nothing native unless [tvosProbesEnabled].
class TvosProbePage extends StatefulWidget {
  const TvosProbePage({super.key, this.probe = const TvosProbeChannel()});

  /// The native probe helper; a test passes one on a mocked channel.
  final TvosProbeChannel probe;

  @override
  State<TvosProbePage> createState() => _TvosProbePageState();
}

class _TvosProbePageState extends State<TvosProbePage>
    with SingleTickerProviderStateMixin {
  /// Completes when the page that came last has left, and is null when none
  /// is there. A page is built before the one it replaces is disposed, and a
  /// route keeps the page under it; each page waits here for the one before
  /// it, so that one has released and ended its session before the next
  /// begins.
  static Future<void>? _lastPageGone;

  /// Steps run one after another, so a texture is always released before the
  /// next one is created.
  Future<void> _queue = Future<void>.value();

  Future<void>? _previousPageGone;
  final Completer<void> _gone = Completer<void>();

  late final Ticker _ticker = createTicker(_onTick);

  /// The helper this page began with, which its leave step still needs after
  /// the widget is gone.
  late final TvosProbeChannel _probe;

  /// The native probe session, between the enter and the leave step.
  int? _session;
  _ProbeRun? _run;
  String _status = 'idle';

  @override
  void initState() {
    super.initState();
    _probe = widget.probe;
    if (!tvosProbesEnabled) return;
    _previousPageGone = _lastPageGone;
    _lastPageGone = _gone.future;
    _enqueue(_enter);
    _enqueue(() => _start(_modes.first));
  }

  @override
  void dispose() {
    _ticker.dispose();
    if (tvosProbesEnabled) {
      final run = _run;
      _run = null;
      run?.ended = true;
      _enqueue(() => _leave(run));
    }
    super.dispose();
  }

  void _enqueue(Future<void> Function() action) {
    _queue = _queue.then((_) async {
      try {
        await action();
      } catch (error) {
        // A failed step must not stop the steps queued after it.
        if (mounted) setState(() => _status = 'failed: $error');
      }
    });
  }

  Future<void> _enter() async {
    final previousPageGone = _previousPageGone;
    if (previousPageGone != null) {
      if (mounted) {
        setState(() => _status = 'waiting for the previous page to leave');
      }
      await previousPageGone;
    }
    // The page can be gone before its turn comes, and then begins nothing.
    if (!mounted) return;
    _session = await _probe.beginSession();
    await _probe.mark('page enter');
  }

  /// Runs after every other step of the page, a start in flight included, so
  /// it is the one place that releases [run] once the page is gone.
  Future<void> _leave(_ProbeRun? run) async {
    try {
      await _release(run);
    } finally {
      try {
        await _endSession();
      } finally {
        _gone.complete();
        if (identical(_lastPageGone, _gone.future)) _lastPageGone = null;
      }
    }
  }

  Future<void> _endSession() async {
    final session = _session;
    _session = null;
    if (session == null) return;
    try {
      await _probe.mark('page leave');
    } finally {
      await _probe.endSession(session);
    }
  }

  Future<void> _publish(_ProbeRun run) async {
    final inputs = await _probe.publishInputs(
      session: run.inputsSession,
      sceneId: run.mode.sceneId,
      tier: run.mode.tier,
      variant: run.variant,
      frameIndex: run.frameIndex,
    );
    run.inputsSession = inputs.session;
    run.generation = inputs.snapshotGeneration;
  }

  Future<void> _start(_ProbeMode mode) async {
    // Without a session the status says why, and there is nothing to stop.
    if (_session == null) return;
    await _stop();
    if (!mounted) return;
    final run = _ProbeRun(mode);
    // The page owns the run from here, so leaving during the calls below
    // ends it and releases whatever they made.
    _run = run;
    final (width, height) = mode.sizes[run.sizeIndex];

    try {
      await _probe.mark('start ${mode.label} ${width}x$height');
      if (run.ended) return;
      if (mode.kind == _ProbeKind.debugTexture) {
        run.textureId = await _probe.createDebugTexture(width, height);
      } else {
        if (mode.kind == _ProbeKind.scene) {
          // Published before the renderer exists, so its first frame already
          // reads these inputs and not its defaults.
          await _publish(run);
          if (run.ended) return;
        }
        final controller = RuneGlTextureController();
        run.controller = controller;
        // Without directories the renderer uses its embedded shaders and
        // keeps no program cache, so every start compiles from source.
        run.textureId = await controller.create(
          width: width,
          height: height,
          shaderDir: '',
          assetDir: '',
          sceneId: mode.sceneId,
        );
      }
    } catch (error) {
      if (run.ended) return;
      _run = null;
      await _release(run);
      await _probe.mark('failed ${mode.label}: $error');
      if (mounted) setState(() => _status = '${mode.label} failed: $error');
      return;
    }

    if (run.ended) return;
    setState(() => _status = _describe());
    if (run.controller != null) unawaited(_ticker.start());
  }

  Future<void> _stop() async {
    final run = _run;
    _run = null;
    run?.ended = true;
    if (mounted) {
      if (_ticker.isActive) _ticker.stop();
      setState(() => _status = 'idle');
    }
    await _release(run);
  }

  /// Gives back everything [run] holds on the native side, once. The inputs
  /// go last and in any case, so a failed scene does not leave them to the
  /// next renderer; a run that published none has none to remove.
  Future<void> _release(_ProbeRun? run) async {
    if (run == null || run.released) return;
    run.released = true;
    run.ended = true;
    final controller = run.controller;
    final textureId = run.textureId;
    try {
      if (controller != null) {
        await controller.dispose();
      } else if (textureId != null) {
        await _probe.disposeDebugTexture(textureId);
      }
    } finally {
      try {
        if (run.inputsSession != 0) {
          await _probe.clearInputs(run.inputsSession);
        }
      } finally {
        await _probe.mark('stopped ${run.mode.label}');
      }
    }
  }

  void _onTick(Duration elapsed) {
    final run = _run;
    final controller = run?.controller;
    if (run == null || controller == null || run.frameInFlight) return;
    run.frameInFlight = true;
    unawaited(
      _renderFrame(run, controller).whenComplete(() {
        run.frameInFlight = false;
      }),
    );
  }

  /// Draws one frame of [run], which can end while a call is in flight: the
  /// frame then stops where it is.
  Future<void> _renderFrame(
    _ProbeRun run,
    RuneGlTextureController controller,
  ) async {
    try {
      if (run.mode.kind == _ProbeKind.scene) {
        await _publish(run);
        if (run.ended) return;
        if (!run.frozen) run.frameIndex += 1;
      }
      await controller.markFrameAvailable();
    } catch (error) {
      if (run.ended) return;
      if (_ticker.isActive) _ticker.stop();
      unawaited(_probe.mark('frame failed ${run.mode.label}: $error'));
      setState(() => _status = '${run.mode.label} stopped: $error');
      return;
    }
    if (!run.ended && run.frameIndex % _statusEveryFrames == 0) {
      setState(() => _status = _describe());
    }
  }

  Future<void> _resize() async {
    final run = _run;
    final textureId = run?.textureId;
    if (run == null || textureId == null) return;
    run.sizeIndex = 1 - run.sizeIndex;
    final (width, height) = run.mode.sizes[run.sizeIndex];
    await _probe.mark('resize ${run.mode.label} ${width}x$height');
    if (run.ended) return;
    final controller = run.controller;
    if (controller != null) {
      await controller.resize(width, height);
    } else {
      await _probe.resizeDebugTexture(textureId, width, height);
    }
    if (!run.ended) setState(() => _status = _describe());
  }

  Future<void> _toggleVariant() async {
    final run = _run;
    if (run == null) return;
    run.variant = 1 - run.variant;
    await _probe.mark('inputs ${run.variant == 0 ? 'A' : 'B'}');
    if (!run.ended) setState(() => _status = _describe());
  }

  Future<void> _toggleFrozen() async {
    final run = _run;
    if (run == null) return;
    run.frozen = !run.frozen;
    await _probe.mark(
      'clock ${run.frozen ? 'frozen' : 'running'} at frame ${run.frameIndex}',
    );
    if (!run.ended) setState(() => _status = _describe());
  }

  String _describe() {
    final run = _run;
    if (run == null) return 'idle';
    final mode = run.mode;
    final (width, height) = mode.sizes[run.sizeIndex];
    final base = '${mode.label}  texture ${run.textureId}  ${width}x$height';
    if (mode.kind != _ProbeKind.scene) return base;
    return '$base  tier ${mode.tier}  inputs ${run.variant == 0 ? 'A' : 'B'}  '
        'clock ${run.frozen ? 'frozen' : 'running'}  frame ${run.frameIndex}  '
        'generation ${run.generation}';
  }

  @override
  Widget build(BuildContext context) {
    if (!tvosProbesEnabled) return const SizedBox.shrink();

    final textureId = _run?.textureId;
    return PageContentFrame(
      child: Padding(
        padding: const EdgeInsets.symmetric(horizontal: 48, vertical: 16),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Wrap(
              spacing: 8,
              runSpacing: 8,
              children: [
                for (final (index, mode) in _modes.indexed)
                  Button(
                    autofocus: index == 0,
                    onPressed: () => _enqueue(() => _start(mode)),
                    child: Text(mode.label),
                  ),
                Button(
                  onPressed: () => _enqueue(_toggleVariant),
                  child: const Text('Inputs A/B'),
                ),
                Button(
                  onPressed: () => _enqueue(_toggleFrozen),
                  child: const Text('Freeze clock'),
                ),
                Button(
                  onPressed: () => _enqueue(_resize),
                  child: const Text('Resize'),
                ),
                Button(
                  onPressed: () => _enqueue(_stop),
                  child: const Text('Stop'),
                ),
              ],
            ),
            const SizedBox(height: 12),
            Text(_status),
            const SizedBox(height: 12),
            SizedBox(
              width: 960,
              height: 540,
              child: textureId == null
                  ? const ColoredBox(color: Colors.black)
                  : Texture(
                      textureId: textureId,
                      filterQuality: FilterQuality.none,
                    ),
            ),
          ],
        ),
      ),
    );
  }
}
