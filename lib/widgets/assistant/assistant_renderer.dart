import 'dart:async';
import 'dart:math' as math;
import 'dart:ui' as ui;

import 'package:flutter/foundation.dart';
import 'package:flutter/scheduler.dart';
import 'package:flutter/widgets.dart';

import '../../bindings/bindings.dart';
import '../../utils/character.dart';
import '../../utils/rune_log.dart';
import '../visualizer/engine/tier_frame_pace.dart';
import 'assistant_bellamy.dart';
import 'assistant_cast.dart';

/// The asset of the shader that draws the assistant's sheep alone, on transparency.
const String kAssistantSheepShaderAsset =
    'lib/shaders/visualizer/bellamy_assistant.frag';

/// How long the character's enter and exit envelopes play, and how far the
/// character slides while they do, as a fraction of its box. The window waits
/// out the exit before it unmounts the view.
const Duration kAssistantPresenceDuration = Duration(milliseconds: 220);
const double kAssistantPresenceSlide = 0.08;

/// Draws the character the assistant window hosts, from the poses its clock
/// produces ([Character.frames]).
///
/// The poses arrive at the character clock's 20 ticks a second; between two of
/// them the view slides the offsets, the ears and the wool the way the Bellamy
/// scene slides its blocks, and draws on the frames [TierFramePace.shared]
/// picks for [targetFps]. The sheep's fills carry their coverage as alpha, so
/// the window stays transparent around it.
///
/// The character enters and leaves through a presence envelope: it fades and
/// slides a little way up on the way in, and back down on the way out, keeping
/// its last pose drawn until the exit finishes. Its size never changes.
///
/// The art faces left; when a frame says the character faces right the view
/// mirrors it horizontally, so it faces the way it walks. Only the character
/// flips — the bubble is a sibling of this view and never mirrors.
class AssistantCharacterView extends StatefulWidget {
  final Character character;

  /// The outfit the sheep wears; the window owns it and the skin option
  /// changes it live.
  final ValueListenable<AssistantSkin> skin;
  final double targetFps;

  const AssistantCharacterView({
    super.key,
    required this.character,
    required this.skin,
    this.targetFps = 30,
  });

  @override
  State<AssistantCharacterView> createState() => _AssistantCharacterViewState();
}

class _AssistantCharacterViewState extends State<AssistantCharacterView>
    with TickerProviderStateMixin {
  final Stopwatch _clock = Stopwatch()..start();
  final ValueNotifier<Float32List> _blocks = ValueNotifier(Float32List(0));
  final ValueNotifier<int> _facing = ValueNotifier(-1);
  late final AnimationController _presence = AnimationController(
    vsync: this,
    duration: kAssistantPresenceDuration,
  );

  StreamSubscription<CharacterFrameSignal>? _frames;
  StreamSubscription<CharacterEvent>? _events;
  Ticker? _ticker;
  ui.FragmentShader? _shader;
  CharacterFrameSignal? _previous;
  CharacterFrameSignal? _current;
  int _currentAt = 0;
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
      _syncTicker();
    });
    _events = widget.character.events.listen((event) {
      if (_disposed) return;
      if (event is CharacterEventShow) {
        _presence.animateTo(1, curve: Curves.easeOut);
        _syncTicker();
      } else if (event is CharacterEventHide) {
        _presence.animateTo(0, curve: Curves.easeIn);
      }
    });
    _presence.addStatusListener((status) {
      if (_disposed) return;
      final isHidden = _presence.value == 0.0 && !status.isAnimating;
      if (isHidden && _blocks.value.isNotEmpty) {
        _blocks.value = Float32List(0);
      }
      if (status == AnimationStatus.dismissed ||
          status == AnimationStatus.completed) {
        _syncTicker();
      }
    });
    _ticker = createTicker(_onTick);
    unawaited(_loadShader());
    // The window shows the character as it opens; the enter plays from the
    // first mount even if the Show event lands before this subscription.
    _presence.animateTo(1, curve: Curves.easeOut);
    _syncTicker();
  }

  void _syncTicker() {
    if (_disposed || _ticker == null) return;
    final current = _current;
    final hasVisibleContent =
        current != null && current.visible && current.blocks.isNotEmpty;
    final isHidden = _presence.value == 0.0 && !_presence.isAnimating;
    final shouldTick = hasVisibleContent && !isHidden;
    if (shouldTick) {
      if (!_ticker!.isTicking) {
        _ticker!.start();
      }
    } else {
      if (_ticker!.isTicking) {
        _ticker!.stop();
      }
    }
  }

  Future<void> _loadShader() async {
    try {
      final program = await ui.FragmentProgram.fromAsset(
        kAssistantSheepShaderAsset,
      );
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
    if (current == null || !current.visible || current.blocks.isEmpty) {
      // The exit keeps the last pose drawn while the envelope fades it out;
      // the status listener clears the blocks once it lands at zero.
      return;
    }
    final previous = _previous ?? current;
    final alpha = ((_clock.elapsedMicroseconds - _currentAt) / 50000).clamp(
      0.0,
      1.0,
    );
    _blocks.value = lerpShaderBlocks(
      previous.blocks,
      current.blocks,
      current.jumps,
      alpha,
    );
  }

  @override
  void dispose() {
    _disposed = true;
    _frames?.cancel();
    _events?.cancel();
    _ticker?.dispose();
    _presence.dispose();
    _shader?.dispose();
    _blocks.dispose();
    _facing.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    return AssistantPresence(
      animation: _presence,
      child: ValueListenableBuilder<int>(
        valueListenable: _facing,
        builder: (context, facing, child) => Transform(
          alignment: Alignment.center,
          transform: Matrix4.diagonal3Values(
            facing > 0 ? -1.0 : 1.0,
            1.0,
            1.0,
          ),
          child: child,
        ),
        child: CustomPaint(
          painter: _AssistantSheepPainter(shader: _shader, blocks: _blocks),
          size: Size.infinite,
        ),
      ),
    );
  }
}

/// The envelope a character enters and leaves with: it fades and slides a little
/// way up as [animation] goes from 0 to 1.
class AssistantPresence extends StatelessWidget {
  final Animation<double> animation;
  final Widget child;

  const AssistantPresence({
    super.key,
    required this.animation,
    required this.child,
  });

  @override
  Widget build(BuildContext context) => FadeTransition(
    opacity: animation,
    child: AnimatedBuilder(
      animation: animation,
      builder: (context, child) => FractionalTranslation(
        translation: Offset(0, (1 - animation.value) * kAssistantPresenceSlide),
        child: child,
      ),
      child: child,
    ),
  );
}

Future<ui.FragmentProgram>? _maskProgram;

/// The sheep's silhouette as horizontal runs of [cell]-sized cells, in
/// [canvas]-local logical pixels, read from the shader's own alpha: the same
/// program the window draws with, rendered once into a tiny offscreen picture
/// per refresh. Reading the render keeps the mask exact instead of mirroring
/// the shader's distance math on the CPU, where the two could drift apart.
/// [mirrored] flips it the way the view flips a right-facing character.
Future<List<Rect>> bellamySheepInputRects(
  Float32List blocks,
  Rect canvas, {
  bool mirrored = false,
  double cell = 4,
}) async {
  if (blocks.isEmpty) return const [];
  final program = await (_maskProgram ??= ui.FragmentProgram.fromAsset(
    kAssistantSheepShaderAsset,
  ));
  final shader = program.fragmentShader();
  final scale = canvas.width / kBellamyCanvasWidth;
  final cols = (canvas.width / cell).ceil();
  final rows = (canvas.height / cell).ceil();
  shader.setFloat(0, cols.toDouble());
  shader.setFloat(1, rows.toDouble());
  for (var i = 0; i < blocks.length; i++) {
    shader.setFloat(2 + i, blocks[i]);
  }
  // One pixel per cell: the shader's own anti-aliasing then averages the cell.
  shader.setFloat(2 + blocks.length, scale / cell);
  final recorder = ui.PictureRecorder();
  Canvas(recorder).drawRect(
    Rect.fromLTWH(0, 0, cols.toDouble(), rows.toDouble()),
    Paint()..shader = shader,
  );
  final image = await recorder.endRecording().toImage(cols, rows);
  final data = await image.toByteData();
  image.dispose();
  shader.dispose();
  if (data == null) return const [];
  final rects = <Rect>[];
  for (var r = 0; r < rows; r++) {
    var run = -1;
    for (var c = 0; c <= cols; c++) {
      var covered = false;
      if (c < cols) {
        final src = mirrored ? cols - 1 - c : c;
        covered = data.getUint8((r * cols + src) * 4 + 3) > 127;
      }
      if (covered && run < 0) run = c;
      if (!covered && run >= 0) {
        rects.add(Rect.fromLTWH(run * cell, r * cell, (c - run) * cell, cell));
        run = -1;
      }
    }
  }
  return rects;
}

class _AssistantSheepPainter extends CustomPainter {
  final ui.FragmentShader? shader;
  final ValueNotifier<Float32List> blocks;

  _AssistantSheepPainter({required this.shader, required this.blocks})
    : super(repaint: blocks);

  @override
  void paint(Canvas canvas, Size size) {
    final shader = this.shader;
    final data = blocks.value;
    if (shader == null || data.isEmpty || size.isEmpty) return;
    // FlutterFragCoord is in the canvas' logical space, so the sheep's canvas
    // size goes in as logical pixels too; the view's own scale maps it to the
    // window's device pixels.
    shader.setFloat(0, size.width);
    shader.setFloat(1, size.height);
    for (var i = 0; i < data.length; i++) {
      shader.setFloat(2 + i, data[i]);
    }
    shader.setFloat(
      2 + data.length,
      math.min(
        size.width / kBellamyCanvasWidth,
        size.height / kBellamyCanvasHeight,
      ),
    );
    canvas.drawRect(Offset.zero & size, Paint()..shader = shader);
  }

  @override
  bool shouldRepaint(covariant _AssistantSheepPainter oldDelegate) =>
      oldDelegate.shader != shader;
}
