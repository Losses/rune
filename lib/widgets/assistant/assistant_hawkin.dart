import 'dart:async';
import 'dart:collection';
import 'dart:math' as math;
import 'dart:ui' as ui;

import 'package:flutter/foundation.dart';
import 'package:flutter/scheduler.dart';
import 'package:flutter/widgets.dart';

import '../../bindings/bindings.dart'
    show
        CharacterEvent,
        CharacterEventHide,
        CharacterEventShow,
        CharacterFrameSignal;
import '../../utils/character.dart';
import '../../utils/rune_log.dart';
import '../visualizer/engine/tier_frame_pace.dart';
import 'assistant_bounds.dart';
import 'assistant_cast.dart';
import 'assistant_figure.dart';
import 'assistant_hand_engine.dart';
import 'assistant_hand_worker.dart';
import 'assistant_renderer.dart';

/// The gloves of the hand, in the order of `hand-puppet/src/skin.rs`.
const List<AssistantSkin> kHawkinSkins = [
  AssistantSkin(name: 'Classic', id: 0),
  AssistantSkin(name: 'Sakura', id: 1),
  AssistantSkin(name: 'Strawberry', id: 2),
  AssistantSkin(name: 'Butter', id: 3),
  AssistantSkin(name: 'Mint', id: 4),
  AssistantSkin(name: 'Sky', id: 5),
  AssistantSkin(name: 'Lavender', id: 6),
  AssistantSkin(name: 'Midnight', id: 7),
];

/// Half the height of the world in the window, in metres. The library puts the resting
/// hand where the sheep stands: it is centered on (150, 252) there.
const double kHawkinHalfHeight = 0.2364;

/// The fingertips of the hand in the window, in logical pixels.
const Offset kHawkinHeadAnchor = Offset(150, 186);

/// How often the hand is drawn: while it acts or hears music, and while it only
/// breathes.
const int kHawkinMovingFps = 60;
const int kHawkinRestingFps = 30;

/// How many metres one logical pixel of the box is.
double get kHawkinMetresPerPixel =>
    2 * kHawkinHalfHeight / kAssistantOverlaySize.height;

/// A picture of the hand that is ready to be shown.
class HandImage {
  final ui.Image image;

  /// Where it is in the box, as fractions of the box.
  final Rect place;

  const HandImage(this.image, this.place);

  void dispose() => image.dispose();
}

/// Hawkin, a gloved hand that dances.
///
/// The puppet runs in this process, in an isolate of its own, at the rate of the
/// display. Its pictures never cross the process boundary: the runtime's frames
/// only carry which act was asked for, and the music comes through [hear].
class HawkinFigure implements AssistantFigure {
  final HandDancer Function() _createEngine;
  HandDancer? _engine;
  bool _failed = false;

  /// The act the runtime asked for last. Its count goes up with every request.
  int _cue = 0;

  final ValueNotifier<HandImage?> _image = ValueNotifier(null);

  /// The pictures that wait to be shown, when each was asked for, and its
  /// frame number. Every refresh shows one of them, so that they come as
  /// evenly as they were drawn.
  final Queue<(HandImage?, Stopwatch, int)> _ready = Queue();

  /// The numbers of the last picture that was asked for and of the last one that
  /// got ready. The GPU may finish a later one first.
  int _asked = 0;
  int _newest = 0;
  int _newestTaken = 0;
  int _lastMovingNumber = 0;
  int _presentedNumber = 0;

  /// What was drawn last, the size of its whole picture, and what is on its way
  /// to the GPU.
  HandPatch? _patch;
  int _pixelWidth = 0;
  int _pixelHeight = 0;
  final Set<HandPatch> _copied = Set.identity();

  /// How many pictures are being drawn, and how many are on their way.
  int _drawing = 0;
  int _uploading = 0;

  /// One picture may still be drawn, and one be on its way, when the next is
  /// asked for. One that takes a little longer than a frame then costs no frame.
  /// No more than so many wait to be shown either.
  static const int _most = 2;

  /// The time that has passed since the last picture that was asked for.
  double _waited = 0;

  /// How many seconds a picture takes from its drawing to the screen, on average.
  double _shownAfter = _displayFrame;
  static const double _displayFrame = 1 / 60;

  /// Outward padding added around the active hand bounds while moving, in
  /// logical pixels, so fast swings stay inside the click-through mask.
  static const double _motionPad = 48.0;

  /// Inner headroom required inside [_motionEnvelope] before expanding it, in
  /// logical pixels, giving the compositor lookahead before the hand paints.
  static const double _motionHeadroom = 16.0;

  /// Time after motion stops before collapsing back to tight resting runs.
  static const double _settleSeconds = 0.4;

  /// Interval between periodic shrink checks while continuously moving.
  static const double _shrinkWindowSeconds = 2.0;

  /// Minimum inward shift on any edge before shrinking [_motionEnvelope].
  static const double _shrinkThreshold = 24.0;

  /// Allowed drift from [_restingAnchor] before refreshing tight resting runs.
  static const double _restingDrift = 4.0;

  bool _disposed = false;
  double _travel = 0;
  bool _moving = false;
  double _elapsed = 0;
  Rect? _motionEnvelope;
  Rect? _recentBounds;
  double _recentWindowStart = 0;
  double _lastMovedAt = 0;
  Rect? _restingAnchor;

  /// How far the window may go to the left and to the right, in logical pixels.
  (double, double) Function()? leeway;

  /// The hand walked: the window goes along by so many logical pixels.
  void Function(double pixels)? onWalk;

  /// The input mask changed and should be pushed to the window immediately.
  VoidCallback? onInputChanged;

  HawkinFigure({HandDancer Function()? createEngine})
    : _createEngine = createEngine ?? HandWorker.new;

  /// The whole window, so that no act is cut before its edge.
  @override
  Size get boxSize => kAssistantOverlaySize;

  @override
  List<String> get dances => const [
    'Stroll',
    'DanceSnaps',
    'Vogue',
    'JazzHand',
    'DanceHorns',
    'Drum',
    'RideWave',
    'Conduct',
  ];

  @override
  String? get thanks => 'SmallHeart';

  @override
  Offset headInBox(Rect box) => box.topLeft + kHawkinHeadAnchor;

  @override
  Rect canvasInBox(Rect box) => box;

  @override
  Widget view(Character character, ValueListenable<AssistantSkin> skin) =>
      AssistantHandView(character: character, figure: this);

  /// The picture the view paints.
  ValueListenable<HandImage?> get image => _image;

  /// How many times a second the hand asks to be drawn now.
  int get fps => _moving ? kHawkinMovingFps : kHawkinRestingFps;

  HandDancer? get _hand {
    if (_engine == null && !_failed && !_disposed) {
      try {
        _engine = _createEngine();
      } on Object catch (error) {
        _fail(error);
      }
    }
    return _engine;
  }

  @override
  void wear(AssistantSkin skin) => _hand?.wear(skin.id);

  @override
  void hear(Float32List signal, {double age = 0}) =>
      _hand?.hear(signal, age: age + _shownAfter);

  /// Read the act a frame of the runtime asks for.
  void follow(CharacterFrameSignal frame) {
    if (frame.blocks.length < 2) return;
    final count = frame.blocks[0].toInt();
    if (count == _cue) return;
    _cue = count;
    _hand?.play(frame.blocks[1].toInt());
  }

  /// Let [seconds] pass and draw the hand with [pixelRatio] pixels to a logical
  /// one. While [_most] pictures are being drawn, the time waits for the next.
  void step(double seconds, double pixelRatio) {
    final hand = _hand;
    if (hand == null) return;
    _present();
    _elapsed += seconds;
    _waited += seconds;
    if (_drawing >= _most) return;
    final (left, right) = leeway?.call() ?? (0.0, 0.0);
    final moment = HandMoment(
      seconds: _waited,
      left: left * kHawkinMetresPerPixel,
      right: right * kHawkinMetresPerPixel,
      width: (boxSize.width * pixelRatio).round(),
      height: (boxSize.height * pixelRatio).round(),
      halfHeight: kHawkinHalfHeight,
    );
    _waited = 0;
    _drawing++;
    final number = ++_asked;
    final watch = Stopwatch()..start();
    hand
        .show(moment)
        .then(
          (picture) => _take(picture, moment, number, watch),
          onError: _fail,
        );
  }

  /// [picture] can be shown, unless a later one came first.
  void _add(HandImage? picture, int number, Stopwatch watch) {
    if (_disposed || number < _newest) {
      picture?.dispose();
      return;
    }
    _newest = number;
    _ready.add((picture, watch, number));
  }

  /// Show the picture whose turn it is.
  void _present() {
    while (_ready.length > _most) {
      _ready.removeFirst().$1?.dispose();
    }
    if (_ready.isEmpty) return;
    final (picture, watch, number) = _ready.removeFirst();
    _presentedNumber = number;
    final took =
        watch.elapsedMicroseconds / Duration.microsecondsPerSecond +
        _displayFrame;
    _shownAfter += (took - _shownAfter) * 0.1;
    final old = _image.value;
    _image.value = picture;
    old?.dispose();
  }

  void _fail(Object error) {
    if (_failed || _disposed) return;
    _failed = true;
    warn$('Could not make the assistant hand: $error');
    _patch = null;
    _engine?.dispose();
    _engine = null;
  }

  void _take(
    HandPicture picture,
    HandMoment moment,
    int number,
    Stopwatch watch,
  ) {
    _drawing--;
    if (_disposed) return;
    final HandPicture(:step, :patch) = picture;
    _moving = step.acting || step.hearing;
    final walked = step.travel - _travel;
    _travel = step.travel;
    if (walked != 0) onWalk?.call(walked / kHawkinMetresPerPixel);
    final old = _patch;
    _patch = patch;
    _pixelWidth = moment.width;
    _pixelHeight = moment.height;
    if (old != null) _letGo(old);
    Rect? patchRect;
    if (patch != null && _pixelWidth > 0 && _pixelHeight > 0) {
      final clipped = _patchRectInBox(
        patch,
        _pixelWidth,
        _pixelHeight,
      ).intersect(Offset.zero & boxSize);
      if (!clipped.isEmpty) patchRect = clipped;
    }
    if (number >= _newestTaken) {
      _newestTaken = number;
      _updateInputMask(patchRect, number);
    }
    if (patch == null) {
      _add(null, number, watch);
      return;
    }
    // The hand goes on while the GPU is behind. Then this picture is left out.
    if (_uploading < _most) unawaited(_upload(patch, moment, number, watch));
  }

  Rect _scaleRect(Rect rect, Size from, Size to) {
    if (from == to || from.isEmpty) return rect;
    final sx = to.width / from.width;
    final sy = to.height / from.height;
    return Rect.fromLTRB(
      rect.left * sx,
      rect.top * sy,
      rect.right * sx,
      rect.bottom * sy,
    );
  }

  Rect _patchRectInBox(HandPatch patch, int pixelWidth, int pixelHeight) =>
      Rect.fromLTRB(
        patch.left * boxSize.width / pixelWidth,
        patch.top * boxSize.height / pixelHeight,
        (patch.left + patch.width) * boxSize.width / pixelWidth,
        (patch.top + patch.height) * boxSize.height / pixelHeight,
      );

  Rect? _normalizedPlaceInBox(Rect place) {
    final clipped = Rect.fromLTRB(
      place.left * boxSize.width,
      place.top * boxSize.height,
      place.right * boxSize.width,
      place.bottom * boxSize.height,
    ).intersect(Offset.zero & boxSize);
    return clipped.isEmpty ? null : clipped;
  }

  Rect _activeUnion(Rect patchRect) {
    var union = patchRect;
    final displayed = _image.value;
    if (displayed != null) {
      final rect = _normalizedPlaceInBox(displayed.place);
      if (rect != null) union = union.expandToInclude(rect);
    }
    for (final (queued, _, _) in _ready) {
      if (queued != null) {
        final rect = _normalizedPlaceInBox(queued.place);
        if (rect != null) union = union.expandToInclude(rect);
      }
    }
    return union;
  }

  static bool _containsRect(Rect outer, Rect inner) =>
      inner.left >= outer.left &&
      inner.top >= outer.top &&
      inner.right <= outer.right &&
      inner.bottom <= outer.bottom;

  /// Update the click-through mask state from an incoming [patchRect] in
  /// [boxSize] coordinates before the frame is uploaded or presented.
  void _updateInputMask(Rect? patchRect, int number) {
    final fullBox = Offset.zero & boxSize;
    if (_moving) {
      _lastMovingNumber = number;
      _lastMovedAt = _elapsed;
      if (patchRect == null) return;
      _recentBounds = _recentBounds == null
          ? patchRect
          : _recentBounds!.expandToInclude(patchRect);
      final needed = patchRect.inflate(_motionHeadroom).intersect(fullBox);
      final env = _motionEnvelope;
      if (env == null || !_containsRect(env, needed)) {
        final grown = _activeUnion(
          patchRect,
        ).inflate(_motionPad).intersect(fullBox);
        _motionEnvelope = env == null ? grown : env.expandToInclude(grown);
        _restingAnchor = null;
        _recentWindowStart = _elapsed;
        _recentBounds = patchRect;
        onInputChanged?.call();
      } else if (_elapsed - _recentWindowStart >= _shrinkWindowSeconds) {
        final shrunk = _activeUnion(
          _recentBounds ?? patchRect,
        ).inflate(_motionPad).intersect(fullBox);
        if (shrunk.left - env.left >= _shrinkThreshold ||
            shrunk.top - env.top >= _shrinkThreshold ||
            env.right - shrunk.right >= _shrinkThreshold ||
            env.bottom - shrunk.bottom >= _shrinkThreshold) {
          _motionEnvelope = shrunk;
          onInputChanged?.call();
        }
        _recentWindowStart = _elapsed;
        _recentBounds = patchRect;
      }
      return;
    }

    final env = _motionEnvelope;
    if (env != null) {
      var changed = false;
      if (patchRect != null) {
        final needed = patchRect.inflate(_motionHeadroom).intersect(fullBox);
        if (!_containsRect(env, needed)) {
          final grown = _activeUnion(
            patchRect,
          ).inflate(_motionPad).intersect(fullBox);
          _motionEnvelope = env.expandToInclude(grown);
          changed = true;
        }
      }
      if (_elapsed - _lastMovedAt >= _settleSeconds &&
          _presentedNumber > _lastMovingNumber) {
        _motionEnvelope = null;
        _recentBounds = null;
        _restingAnchor = patchRect;
        onInputChanged?.call();
        return;
      }
      if (changed) onInputChanged?.call();
      return;
    }

    if (patchRect == null) return;
    final anchor = _restingAnchor;
    if (anchor == null ||
        !_containsRect(anchor.inflate(_restingDrift), patchRect)) {
      _restingAnchor = patchRect;
      onInputChanged?.call();
    }
  }

  /// The memory of [patch] is free once it is neither the last picture nor being
  /// copied.
  void _letGo(HandPatch patch) {
    if (identical(patch, _patch) || _copied.contains(patch)) return;
    _engine?.reuse(patch);
  }

  Future<void> _upload(
    HandPatch patch,
    HandMoment moment,
    int number,
    Stopwatch watch,
  ) async {
    _uploading++;
    _copied.add(patch);
    ui.ImmutableBuffer? buffer;
    ui.ImageDescriptor? descriptor;
    ui.Codec? codec;
    try {
      final HandPatch(:left, :top, :width, :height) = patch;
      buffer = await ui.ImmutableBuffer.fromUint8List(patch.pixels);
      _copied.remove(patch);
      if (!_disposed) _letGo(patch);
      descriptor = ui.ImageDescriptor.raw(
        buffer,
        width: width,
        height: height,
        pixelFormat: ui.PixelFormat.rgba8888,
      );
      codec = await descriptor.instantiateCodec();
      final frame = await codec.getNextFrame();
      final place = Rect.fromLTWH(
        left / moment.width,
        top / moment.height,
        width / moment.width,
        height / moment.height,
      );
      _add(HandImage(frame.image, place), number, watch);
    } finally {
      codec?.dispose();
      descriptor?.dispose();
      buffer?.dispose();
      if (_copied.remove(patch) && !_disposed) {
        _letGo(patch);
      }
      _uploading--;
    }
  }

  /// The input mask regions for the hand right now, in logical pixels of a
  /// box of [size]. Returns a single padded envelope while moving or settling,
  /// otherwise tight horizontal runs of the current patch.
  List<Rect> currentInputRuns(Size size) {
    final env = _motionEnvelope;
    if (env != null) {
      return [size == boxSize ? env : _scaleRect(env, boxSize, size)];
    }
    final patch = _patch;
    if (patch == null || _pixelWidth <= 0 || _pixelHeight <= 0) {
      return const [];
    }
    return handInputRuns(patch, _pixelWidth, _pixelHeight, size);
  }

  @override
  Future<List<Rect>> inputRuns(CharacterFrameSignal frame, Rect canvas) async =>
      currentInputRuns(canvas.size);

  @override
  void dispose() {
    if (_disposed) return;
    _disposed = true;
    onInputChanged = null;
    _engine?.dispose();
    _engine = null;
    _patch = null;
    _motionEnvelope = null;
    _recentBounds = null;
    _restingAnchor = null;
    _lastMovingNumber = 0;
    _presentedNumber = 0;
    for (final (picture, _, _) in _ready) {
      picture?.dispose();
    }
    _ready.clear();
    _image.value?.dispose();
    _image.dispose();
  }
}

/// The solid parts of a picture of [width] times [height] pixels, of which [patch]
/// is all there is to see, as horizontal runs of [cell]-sized cells in logical
/// pixels of a box of [size]. The middle of a cell stands for all of it.
List<Rect> handInputRuns(
  HandPatch patch,
  int width,
  int height,
  Size size, {
  double cell = 4,
}) {
  final rects = <Rect>[];
  final cols = (size.width / cell).ceil();
  final rows = (size.height / cell).ceil();
  for (var r = 0; r < rows; r++) {
    final y = math.min(
      height - 1,
      ((r + 0.5) * cell / size.height * height).floor(),
    );
    var run = -1;
    for (var c = 0; c <= cols; c++) {
      var covered = false;
      if (c < cols) {
        final x = math.min(
          width - 1,
          ((c + 0.5) * cell / size.width * width).floor(),
        );
        covered = patch.isSolid(x, y);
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

/// The rate nearest to [fps] at which every picture stays for the same number of
/// refreshes on a screen of [refreshRate]: 72 for 60 on a 144 Hz screen.
int evenFps(int fps, double refreshRate) {
  final refreshes = math.max(1, (refreshRate / fps).round());
  return math.max(1, (refreshRate / refreshes).round());
}

/// Draws the hand of a [HawkinFigure] and keeps its time. It enters and leaves
/// with the same envelope as every other character.
class AssistantHandView extends StatefulWidget {
  final Character character;
  final HawkinFigure figure;

  const AssistantHandView({
    super.key,
    required this.character,
    required this.figure,
  });

  @override
  State<AssistantHandView> createState() => _AssistantHandViewState();
}

class _AssistantHandViewState extends State<AssistantHandView>
    with TickerProviderStateMixin {
  late final AnimationController _presence = AnimationController(
    vsync: this,
    duration: kAssistantPresenceDuration,
  );
  late final Ticker _ticker = createTicker(_onTick);
  StreamSubscription<CharacterFrameSignal>? _frames;
  StreamSubscription<CharacterEvent>? _events;
  Duration? _last;

  @override
  void initState() {
    super.initState();
    _frames = widget.character.frames.listen(widget.figure.follow);
    _events = widget.character.events.listen((event) {
      if (event is CharacterEventShow) {
        _presence.animateTo(1, curve: Curves.easeOut);
      } else if (event is CharacterEventHide) {
        _presence.animateTo(0, curve: Curves.easeIn);
      }
    });
    _presence.addStatusListener((_) => _syncTicker());
    _presence.animateTo(1, curve: Curves.easeOut);
    _syncTicker();
  }

  /// The hand moves as long as there is something of it to see.
  void _syncTicker() {
    final visible = _presence.value > 0 || _presence.isAnimating;
    if (visible && !_ticker.isActive) {
      _last = null;
      _ticker.start();
    } else if (!visible && _ticker.isActive) {
      _ticker.stop();
    }
  }

  void _onTick(Duration elapsed) {
    final figure = widget.figure;
    if (!TierFramePace.shared.due(
      SchedulerBinding.instance.currentFrameTimeStamp,
      evenFps(figure.fps, screenRefreshRate(context)),
    )) {
      return;
    }
    final last = _last ?? elapsed;
    _last = elapsed;
    figure.step(
      (elapsed - last).inMicroseconds / Duration.microsecondsPerSecond,
      MediaQuery.devicePixelRatioOf(context),
    );
  }

  @override
  void dispose() {
    _frames?.cancel();
    _events?.cancel();
    _ticker.dispose();
    _presence.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => AssistantPresence(
    animation: _presence,
    child: RepaintBoundary(
      child: CustomPaint(
        painter: _HandPainter(widget.figure.image),
        size: Size.infinite,
      ),
    ),
  );
}

class _HandPainter extends CustomPainter {
  final ValueListenable<HandImage?> image;

  _HandPainter(this.image) : super(repaint: image);

  @override
  void paint(Canvas canvas, Size size) {
    final picture = this.image.value;
    if (picture == null || size.isEmpty) return;
    final HandImage(:image, :place) = picture;
    canvas.drawImageRect(
      image,
      Offset.zero & Size(image.width.toDouble(), image.height.toDouble()),
      Rect.fromLTRB(
        place.left * size.width,
        place.top * size.height,
        place.right * size.width,
        place.bottom * size.height,
      ),
      Paint()..filterQuality = FilterQuality.low,
    );
  }

  @override
  bool shouldRepaint(covariant _HandPainter oldDelegate) =>
      oldDelegate.image != image;
}
