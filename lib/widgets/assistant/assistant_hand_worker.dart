import 'dart:async';
import 'dart:collection';
import 'dart:ffi';
import 'dart:isolate';
import 'dart:typed_data';

import 'package:ffi/ffi.dart';

import 'assistant_hand_engine.dart';

/// A stretch of time for the hand, and the picture that is wanted at its end.
class HandMoment {
  /// How many seconds pass.
  final double seconds;

  /// How far the hand may walk, in metres from where it is.
  final double left;
  final double right;

  /// The size of the picture in pixels, and how many metres it shows above and
  /// below its middle.
  final int width;
  final int height;
  final double halfHeight;

  const HandMoment({
    required this.seconds,
    required this.left,
    required this.right,
    required this.width,
    required this.height,
    required this.halfHeight,
  });
}

/// What became of a [HandMoment].
class HandPicture {
  final HandStep step;

  /// Null when nothing of the hand is to be seen.
  final HandPatch? patch;

  const HandPicture({required this.step, required this.patch});
}

/// The hand as its window uses it. What it is told and what it is asked for
/// happens in that order.
abstract class HandDancer {
  /// See [NativeHandEngine.hear].
  void hear(Float32List signal, {double age = 0});

  /// See [NativeHandEngine.wear].
  void wear(int skin);

  /// See [NativeHandEngine.play].
  void play(int number);

  /// Let time pass and draw. It fails when the hand cannot be made.
  Future<HandPicture> show(HandMoment moment);

  /// Nobody needs the pixels of [patch] any more. Later pictures go there.
  void reuse(HandPatch patch);

  /// No picture is valid after this.
  void dispose();
}

sealed class _Order {
  const _Order();
}

class _Hear extends _Order {
  final Float32List signal;
  final double age;

  const _Hear(this.signal, this.age);
}

class _Wear extends _Order {
  final int skin;

  const _Wear(this.skin);
}

class _Play extends _Order {
  final int number;

  const _Play(this.number);
}

class _Show extends _Order {
  final HandMoment moment;

  /// Where the picture goes.
  final int address;

  const _Show(this.moment, this.address);
}

class _Close extends _Order {
  const _Close();
}

class _Drawn {
  final HandStep step;
  final HandPart? part;

  const _Drawn(this.step, this.part);
}

/// The last word of the isolate: it uses no memory any more.
class _Closed {
  const _Closed();
}

/// Memory for a picture, which both isolates see.
class _Sheet {
  final Pointer<Uint8> pixels;
  final int size;

  _Sheet(this.size) : pixels = malloc<Uint8>(size);
}

/// A [HandDancer] that moves and draws in an isolate of its own. A frame of the
/// hand takes some milliseconds, and on the isolate of the window that made the
/// window miss refreshes. The pictures stay in a few pieces of native memory
/// that are used again and again: as Dart objects, 60 of them a second kept the
/// garbage collector busy all the time.
class HandWorker implements HandDancer {
  final ReceivePort _replies = ReceivePort();

  /// The orders from before the isolate has started.
  final List<_Order> _early = [];
  final Queue<(Completer<HandPicture>, _Sheet)> _asked = Queue();

  /// The memory that is free, and that of the pictures that are in use.
  final List<_Sheet> _free = [];
  final Map<HandPatch, _Sheet> _used = Map.identity();
  SendPort? _orders;
  Object? _failure;
  bool _disposed = false;

  HandWorker() {
    _replies.listen(_receive);
    unawaited(_start());
  }

  Future<void> _start() async {
    try {
      await Isolate.spawn(
        _work,
        _replies.sendPort,
        onError: _replies.sendPort,
        debugName: 'assistant hand',
      );
    } on Object catch (error) {
      _fail(error);
    }
  }

  void _receive(Object? message) {
    switch (message) {
      case final SendPort orders:
        _orders = orders;
        _early.forEach(orders.send);
        _early.clear();
      case final _Drawn drawn:
        final (asked, sheet) = _asked.removeFirst();
        final patch = _patch(drawn.part, sheet);
        if (patch == null) {
          _free.add(sheet);
        } else {
          _used[patch] = sheet;
        }
        asked.complete(HandPicture(step: drawn.step, patch: patch));
      case _Closed():
        _end();
      // An error in the isolate, which ends it, and where it happened.
      case [final Object error, _]:
        _fail(error);
    }
  }

  static HandPatch? _patch(HandPart? part, _Sheet sheet) {
    if (part == null) return null;
    final (:left, :top, :width, :height) = part;
    return HandPatch(
      left: left,
      top: top,
      width: width,
      height: height,
      pixels: sheet.pixels.asTypedList(width * height * 4),
    );
  }

  /// The isolate is gone, or never was there.
  void _fail(Object error) {
    _failure = error;
    _early.clear();
    _replies.close();
    final asked = [..._asked];
    _asked.clear();
    for (final (picture, sheet) in asked) {
      _free.add(sheet);
      if (!_disposed) picture.completeError(error);
    }
    // The pictures from before stay valid until [dispose].
    if (_disposed) _end();
  }

  /// Nobody draws or looks at a picture any more.
  void _end() {
    _replies.close();
    final sheets = [..._free, ..._used.values, for (final (_, s) in _asked) s];
    for (final sheet in sheets) {
      malloc.free(sheet.pixels);
    }
    _free.clear();
    _used.clear();
    _asked.clear();
  }

  void _send(_Order order) {
    if (_disposed || _failure != null) return;
    final orders = _orders;
    if (orders == null) {
      _early.add(order);
    } else {
      orders.send(order);
    }
  }

  @override
  void hear(Float32List signal, {double age = 0}) => _send(_Hear(signal, age));

  @override
  void wear(int skin) => _send(_Wear(skin));

  @override
  void play(int number) => _send(_Play(number));

  @override
  Future<HandPicture> show(HandMoment moment) {
    final failure = _failure;
    if (failure != null) return Future.error(failure);
    if (_disposed) return Future.error(StateError('the hand is gone'));
    final asked = Completer<HandPicture>();
    final sheet = _sheet(moment.width * moment.height * 4);
    _asked.add((asked, sheet));
    _send(_Show(moment, sheet.pixels.address));
    return asked.future;
  }

  /// Memory for [size] bytes. What is left from pictures of another size goes.
  _Sheet _sheet(int size) {
    while (_free.isNotEmpty) {
      final sheet = _free.removeLast();
      if (sheet.size == size) return sheet;
      malloc.free(sheet.pixels);
    }
    return _Sheet(size);
  }

  @override
  void reuse(HandPatch patch) {
    final sheet = _used.remove(patch);
    if (sheet != null) _free.add(sheet);
  }

  /// Pictures that are still asked for come, and nobody should look at them.
  @override
  void dispose() {
    if (_disposed) return;
    // The isolate may still draw. The memory goes when it has answered.
    _send(const _Close());
    _disposed = true;
    if (_failure != null) _end();
  }
}

/// The isolate of a [HandWorker].
void _work(SendPort replies) {
  final hand = NativeHandEngine.open();
  final orders = ReceivePort();
  orders.listen((order) {
    switch (order as _Order) {
      case _Hear(:final signal, :final age):
        hand.hear(signal, age: age);
      case _Wear(:final skin):
        hand.wear(skin);
      case _Play(:final number):
        hand.play(number);
      case _Show(:final moment, :final address):
        final step = hand.advance(
          moment.seconds,
          left: moment.left,
          right: moment.right,
        );
        final part = hand.draw(
          moment.width,
          moment.height,
          moment.halfHeight,
          Pointer.fromAddress(address),
        );
        replies.send(_Drawn(step, part));
      case _Close():
        hand.dispose();
        orders.close();
        replies.send(const _Closed());
    }
  });
  replies.send(orders.sendPort);
}
