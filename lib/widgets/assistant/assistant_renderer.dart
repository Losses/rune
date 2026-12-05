import 'dart:async';
import 'dart:math' as math;
import 'dart:typed_data';
import 'dart:ui' as ui;

import 'package:flutter/scheduler.dart';
import 'package:flutter/widgets.dart';

import '../../bindings/bindings.dart';
import '../../utils/character.dart';
import '../../utils/rune_log.dart';
import '../visualizer/engine/tier_frame_pace.dart';
import 'assistant_bellamy.dart';

/// The asset of the shader that draws the assistant's sheep alone, on transparency.
const String kAssistantSheepShaderAsset = 'lib/shaders/assistant/bellamy_assistant.frag';

/// Draws the character the assistant window hosts, from the poses its clock
/// produces ([Character.frames]).
///
/// The poses arrive at the character clock's 20 ticks a second; between two of
/// them the view slides the offsets, the ears and the wool the way the Bellamy
/// scene slides its blocks, and draws on the frames [TierFramePace.shared]
/// picks for [targetFps]. The sheep's fills carry their coverage as alpha, so
/// the window stays transparent around it.
///
/// The art faces left; when a frame says the character faces right the view
/// mirrors it horizontally, so it faces the way it walks. Only the character
/// flips — the bubble is a sibling of this view and never mirrors.
class AssistantCharacterView extends StatefulWidget {
  final Character character;
  final double targetFps;

  const AssistantCharacterView({
    super.key,
    required this.character,
    this.targetFps = 30,
  });

  @override
  State<AssistantCharacterView> createState() => _AssistantCharacterViewState();
}

class _AssistantCharacterViewState extends State<AssistantCharacterView>
    with SingleTickerProviderStateMixin {
  final Stopwatch _clock = Stopwatch()..start();
  final ValueNotifier<Float32List> _blocks = ValueNotifier(Float32List(0));
  final ValueNotifier<int> _facing = ValueNotifier(-1);

  StreamSubscription<CharacterFrameSignal>? _frames;
  Ticker? _ticker;
  ui.FragmentShader? _shader;
  CharacterFrameSignal? _previous;
  CharacterFrameSignal? _current;
  int _currentAt = 0;
  int _ticks = 0;
  bool _disposed = false;

  @override
  void initState() {
    super.initState();
    _frames = widget.character.frames.listen((pose) {
      if (_disposed) return;
      _previous = _current ?? pose;
      _current = pose;
      _currentAt = _clock.elapsedMicroseconds;
      if (_facing.value != pose.facing) _facing.value = pose.facing;
    });
    _ticker = createTicker(_onTick)..start();
    unawaited(_loadShader());
  }

  Future<void> _loadShader() async {
    try {
      final program = await ui.FragmentProgram.fromAsset(kAssistantSheepShaderAsset);
      if (_disposed) return;
      setState(() {
        _shader = program.fragmentShader();
      });
    } on Object catch (error) {
      warn$('Could not load the assistant sheep shader: $error');
    }
  }

  void _onTick(Duration elapsed) {
    if (_disposed || !mounted) return;
    if (!TierFramePace.shared.due(
      SchedulerBinding.instance.currentFrameTimeStamp,
      widget.targetFps.round(),
    )) {
      return;
    }
    final current = _current;
    if (current == null || !current.visible) {
      if (_blocks.value.isNotEmpty) _blocks.value = Float32List(0);
      return;
    }
    final previous = _previous ?? current;
    final alpha = ((_clock.elapsedMicroseconds - _currentAt) / 50000).clamp(
      0.0,
      1.0,
    );
    final pose = alpha >= 1
        ? current
        : lerpCharacterFrame(previous, current, alpha);
    _ticks += 1;
    _blocks.value = bellamySheepBlocks(pose, tick: _ticks);
  }

  @override
  void dispose() {
    _disposed = true;
    _frames?.cancel();
    _ticker?.dispose();
    _shader?.dispose();
    _blocks.dispose();
    _facing.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final pixelRatio = MediaQuery.devicePixelRatioOf(context);
    return ValueListenableBuilder<int>(
      valueListenable: _facing,
      builder: (context, facing, child) => Transform(
        alignment: Alignment.center,
        transform: Matrix4.diagonal3Values(facing > 0 ? -1.0 : 1.0, 1.0, 1.0),
        child: child,
      ),
      child: CustomPaint(
        painter: _AssistantSheepPainter(
          shader: _shader,
          blocks: _blocks,
          pixelRatio: pixelRatio,
        ),
        size: Size.infinite,
      ),
    );
  }
}

class _AssistantSheepPainter extends CustomPainter {
  final ui.FragmentShader? shader;
  final ValueNotifier<Float32List> blocks;
  final double pixelRatio;

  _AssistantSheepPainter({
    required this.shader,
    required this.blocks,
    required this.pixelRatio,
  }) : super(repaint: blocks);

  @override
  void paint(Canvas canvas, Size size) {
    final shader = this.shader;
    final data = blocks.value;
    if (shader == null || data.isEmpty || size.isEmpty) return;
    final physical = size * pixelRatio;
    shader.setFloat(0, physical.width);
    shader.setFloat(1, physical.height);
    for (var i = 0; i < data.length; i++) {
      shader.setFloat(2 + i, data[i]);
    }
    shader.setFloat(
      2 + data.length,
      math.min(
        physical.width / kBellamyCanvasWidth,
        physical.height / kBellamyCanvasHeight,
      ),
    );
    canvas.drawRect(Offset.zero & size, Paint()..shader = shader);
  }

  @override
  bool shouldRepaint(covariant _AssistantSheepPainter oldDelegate) =>
      oldDelegate.shader != shader || oldDelegate.pixelRatio != pixelRatio;
}