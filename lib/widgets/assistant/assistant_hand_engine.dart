import 'dart:ffi';
import 'dart:io';
import 'dart:typed_data';

import 'package:ffi/ffi.dart';

/// What the hand did in a step of time.
class HandStep {
  /// How far it has walked to the right since it was made, in metres.
  final double travel;

  /// Whether an act is on. Otherwise it only grooves or breathes.
  final bool acting;

  /// Whether it hears music.
  final bool hearing;

  const HandStep({
    required this.travel,
    required this.acting,
    required this.hearing,
  });
}

/// The part of a picture of the hand that has something in it.
class HandPatch {
  /// Where it is in the picture, in pixels.
  final int left;
  final int top;
  final int width;
  final int height;

  /// Its rows from the top, premultiplied RGBA.
  final Uint8List pixels;

  const HandPatch({
    required this.left,
    required this.top,
    required this.width,
    required this.height,
    required this.pixels,
  });

  /// Whether the picture is solid at [x] and [y], in pixels of the picture.
  bool isSolid(int x, int y) {
    final (column, row) = (x - left, y - top);
    if (column < 0 || column >= width || row < 0 || row >= height) return false;
    return pixels[(row * width + column) * 4 + 3] > 127;
  }
}

/// Where a [HandPatch] is.
typedef HandPart = ({int left, int top, int width, int height});

final class _Hand extends Opaque {}

final class _Part extends Struct {
  @Uint32()
  external int left;

  @Uint32()
  external int top;

  @Uint32()
  external int width;

  @Uint32()
  external int height;
}

final class _HandState extends Struct {
  @Float()
  external double travel;

  @Uint32()
  external int acting;

  @Uint32()
  external int hearing;
}

typedef _Create = Pointer<_Hand> Function(int seed);
typedef _Destroy = void Function(Pointer<_Hand> hand);
typedef _Hear =
    bool Function(
      Pointer<_Hand> hand,
      Pointer<Float> signal,
      int length,
      double age,
    );
typedef _Wear = bool Function(Pointer<_Hand> hand, int skin);
typedef _Play = bool Function(Pointer<_Hand> hand, int number);
typedef _Advance =
    _HandState Function(
      Pointer<_Hand> hand,
      double seconds,
      double left,
      double right,
    );
typedef _Draw =
    _Part Function(
      Pointer<_Hand> hand,
      int width,
      int height,
      double halfHeight,
      Pointer<Uint8> into,
    );

/// The puppet behind Hawkin (`hand-puppet/src/ffi.rs`): it hears the music,
/// decides what to do, moves and draws itself. The assistant process calls the
/// native library directly and starts no Rust hub for it.
class NativeHandEngine {
  final _Destroy _destroy;
  final _Hear _hear;
  final _Play _play;
  final _Wear _wear;
  final _Advance _advance;
  final _Draw _draw;

  Pointer<_Hand> _hand;
  Pointer<Float> _signal = nullptr;
  int _signalLength = 0;

  NativeHandEngine._(DynamicLibrary library, int seed)
    : _destroy = library
          .lookupFunction<Void Function(Pointer<_Hand>), _Destroy>(
            'rune_hand_destroy',
          ),
      _hear = library
          .lookupFunction<
            Bool Function(Pointer<_Hand>, Pointer<Float>, Size, Double),
            _Hear
          >('rune_hand_hear'),
      _wear = library
          .lookupFunction<Bool Function(Pointer<_Hand>, Uint32), _Wear>(
            'rune_hand_wear',
          ),
      _play = library
          .lookupFunction<Bool Function(Pointer<_Hand>, Int32), _Play>(
            'rune_hand_play',
          ),
      _advance = library
          .lookupFunction<
            _HandState Function(Pointer<_Hand>, Double, Float, Float),
            _Advance
          >('rune_hand_advance'),
      _draw = library
          .lookupFunction<
            _Part Function(
              Pointer<_Hand>,
              Uint32,
              Uint32,
              Float,
              Pointer<Uint8>,
            ),
            _Draw
          >('rune_hand_draw'),
      _hand = library.lookupFunction<Pointer<_Hand> Function(Uint64), _Create>(
        'rune_hand_create',
      )(seed) {
    if (_hand == nullptr) throw StateError('the native hand was not made');
  }

  /// Make a hand from [library], the app's own native library by default.
  factory NativeHandEngine.open({DynamicLibrary? library, int? seed}) =>
      NativeHandEngine._(
        library ?? DynamicLibrary.open(_libraryName()),
        seed ?? DateTime.now().microsecondsSinceEpoch,
      );

  static String _libraryName() {
    if (Platform.isWindows) return 'hub.dll';
    if (Platform.isMacOS) return 'rinf.framework/rinf';
    return 'libhub.so';
  }

  /// Let it hear the music, as `VisualizerMusicSignal.music` has it. It is
  /// [age] seconds old by the time the next picture is seen.
  void hear(Float32List signal, {double age = 0}) {
    if (_hand == nullptr) return;
    if (signal.length > _signalLength) {
      if (_signal != nullptr) malloc.free(_signal);
      _signal = malloc<Float>(signal.length);
      _signalLength = signal.length;
    }
    _signal.asTypedList(signal.length).setAll(0, signal);
    _hear(_hand, _signal, signal.length, age);
  }

  /// Put on the glove with this id of `kHawkinSkins`.
  void wear(int skin) {
    if (_hand != nullptr) _wear(_hand, skin);
  }

  /// Do the act with this number of `visualizer/characters/hawkin.toml`.
  void play(int number) {
    if (_hand != nullptr) _play(_hand, number);
  }

  /// Let [seconds] pass. It may walk [left] and [right] metres from where it is.
  HandStep advance(double seconds, {double left = 0, double right = 0}) {
    if (_hand == nullptr) {
      return const HandStep(travel: 0, acting: false, hearing: false);
    }
    final state = _advance(_hand, seconds, left, right);
    return HandStep(
      travel: state.travel,
      acting: state.acting != 0,
      hearing: state.hearing != 0,
    );
  }

  /// Draw a picture of [width] times [height] pixels that shows [halfHeight]
  /// metres above and below its middle. The part of it that has something in it
  /// goes to [into], which has room for all of it. Null is for no such part.
  HandPart? draw(
    int width,
    int height,
    double halfHeight,
    Pointer<Uint8> into,
  ) {
    if (_hand == nullptr) return null;
    final part = _draw(_hand, width, height, halfHeight, into);
    if (part.width == 0) return null;
    return (
      left: part.left,
      top: part.top,
      width: part.width,
      height: part.height,
    );
  }

  void dispose() {
    if (_hand != nullptr) _destroy(_hand);
    _hand = nullptr;
    if (_signal != nullptr) malloc.free(_signal);
    _signal = nullptr;
    _signalLength = 0;
  }
}
