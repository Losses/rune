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
  late final Ticker _ticker = createTicker(_onTick);

  /// Mode changes run one after another, so a texture is always released
  /// before the next one is created.
  Future<void> _queue = Future<void>.value();

  _ProbeMode? _mode;
  int? _textureId;
  RuneGlTextureController? _controller;
  int _sizeIndex = 0;
  int _variant = 0;
  bool _frozen = false;
  int _frameIndex = 0;
  int _generation = 0;
  bool _frameInFlight = false;
  String _status = 'idle';

  @override
  void initState() {
    super.initState();
    if (!tvosProbesEnabled) return;
    unawaited(widget.probe.mark('page enter'));
    _enqueue(() => _start(_modes.first));
  }

  @override
  void dispose() {
    _ticker.dispose();
    if (tvosProbesEnabled) {
      final mode = _mode;
      final textureId = _textureId;
      final controller = _controller;
      _mode = null;
      _textureId = null;
      _controller = null;
      final probe = widget.probe;
      _enqueue(() async {
        await _release(mode, textureId, controller);
        await probe.mark('page leave');
      });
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


  Future<void> _publish(_ProbeMode mode) async {
    final inputs = await widget.probe.publishInputs(
      sceneId: mode.sceneId,
      tier: mode.tier,
      variant: _variant,
      frameIndex: _frameIndex,
    );
    _generation = inputs.snapshotGeneration;
  }

  Future<void> _start(_ProbeMode mode) async {
    await _stop();
    if (!mounted) return;
    _sizeIndex = 0;
    _variant = 0;
    _frozen = false;
    _frameIndex = 0;
    _generation = 0;
    final (width, height) = mode.sizes[_sizeIndex];
    await widget.probe.mark('start ${mode.label} ${width}x$height');

    int? textureId;
    RuneGlTextureController? controller;
    try {
      if (mode.kind == _ProbeKind.debugTexture) {
        textureId = await widget.probe.createDebugTexture(width, height);
      } else {
        if (mode.kind == _ProbeKind.scene) {
          // Published before the renderer exists, so its first frame already
          // reads these inputs and not its defaults.
          await _publish(mode);
        }
        controller = RuneGlTextureController();
        // Without directories the renderer uses its embedded shaders and
        // keeps no program cache, so every start compiles from source.
        textureId = await controller.create(
          width: width,
          height: height,
          shaderDir: '',
          assetDir: '',
          sceneId: mode.sceneId,
        );
      }
    } catch (error) {
      await _release(mode, textureId, controller);
      await widget.probe.mark('failed ${mode.label}: $error');
      if (mounted) setState(() => _status = '${mode.label} failed: $error');
      return;
    }

    if (!mounted) {
      await _release(mode, textureId, controller);
      return;
    }
    setState(() {
      _mode = mode;
      _textureId = textureId;
      _controller = controller;
      _status = _describe();
    });
    if (controller != null) unawaited(_ticker.start());
  }

  Future<void> _stop() async {
    final mode = _mode;
    final textureId = _textureId;
    final controller = _controller;
    if (_ticker.isActive) _ticker.stop();
    if (mounted) {
      setState(() {
        _mode = null;
        _textureId = null;
        _controller = null;
        _status = 'idle';
      });
    }
    await _release(mode, textureId, controller);
  }

  /// Gives back everything a mode holds on the native side. The published
  /// inputs go last and in any case, so a failed scene does not leave them to
  /// the next renderer.
  Future<void> _release(
    _ProbeMode? mode,
    int? textureId,
    RuneGlTextureController? controller,
  ) async {
    if (mode == null) return;
    try {
      if (controller != null) {
        await controller.dispose();
      } else if (textureId != null) {
        await widget.probe.disposeDebugTexture(textureId);
      }
    } finally {
      if (mode.kind == _ProbeKind.scene) {
        await widget.probe.clearInputs();
      }
      await widget.probe.mark('stopped ${mode.label}');
    }
  }

  void _onTick(Duration elapsed) {
    if (_frameInFlight) return;
    _frameInFlight = true;
    unawaited(_renderFrame().whenComplete(() => _frameInFlight = false));
  }

  Future<void> _renderFrame() async {
    final mode = _mode;
    final controller = _controller;
    if (mode == null || controller == null) return;
    try {
      if (mode.kind == _ProbeKind.scene) {
        await _publish(mode);
        if (!_frozen) _frameIndex += 1;
      }
      await controller.markFrameAvailable();
    } catch (error) {
      if (_ticker.isActive) _ticker.stop();
      unawaited(widget.probe.mark('frame failed ${mode.label}: $error'));
      if (mounted) setState(() => _status = '${mode.label} stopped: $error');
      return;
    }
    if (mounted && _frameIndex % _statusEveryFrames == 0) {
      setState(() => _status = _describe());
    }
  }

  Future<void> _resize() async {
    final mode = _mode;
    final textureId = _textureId;
    if (mode == null || textureId == null) return;
    _sizeIndex = 1 - _sizeIndex;
    final (width, height) = mode.sizes[_sizeIndex];
    await widget.probe.mark('resize ${mode.label} ${width}x$height');
    final controller = _controller;
    if (controller != null) {
      await controller.resize(width, height);
    } else {
      await widget.probe.resizeDebugTexture(textureId, width, height);
    }
    if (mounted) setState(() => _status = _describe());
  }

  Future<void> _toggleVariant() async {
    _variant = 1 - _variant;
    await widget.probe.mark('inputs ${_variant == 0 ? 'A' : 'B'}');
    if (mounted) setState(() => _status = _describe());
  }

  Future<void> _toggleFrozen() async {
    _frozen = !_frozen;
    await widget.probe.mark(
      'clock ${_frozen ? 'frozen' : 'running'} at frame $_frameIndex',
    );
    if (mounted) setState(() => _status = _describe());
  }

  String _describe() {
    final mode = _mode;
    if (mode == null) return 'idle';
    final (width, height) = mode.sizes[_sizeIndex];
    final base = '${mode.label}  texture $_textureId  ${width}x$height';
    if (mode.kind != _ProbeKind.scene) return base;
    return '$base  tier ${mode.tier}  inputs ${_variant == 0 ? 'A' : 'B'}  '
        'clock ${_frozen ? 'frozen' : 'running'}  frame $_frameIndex  '
        'generation $_generation';
  }

  @override
  Widget build(BuildContext context) {
    if (!tvosProbesEnabled) return const SizedBox.shrink();

    final textureId = _textureId;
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
