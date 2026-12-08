import 'dart:async';

import 'package:flutter/foundation.dart';

import '../bindings/bindings.dart';
import 'api/character.dart';

/// A queued request's handle, as the Microsoft Agent character methods return. Pass it to [Character.wait]
/// to hold the queue until it ends, or to [Character.stop] to cancel it.
@immutable
class CharacterRequest {
  final int id;

  const CharacterRequest(this.id);

  @override
  bool operator ==(Object other) =>
      identical(this, other) || (other is CharacterRequest && other.id == id);

  @override
  int get hashCode => id.hashCode;
}

/// One desktop assistant, in the shape of the Microsoft Agent character object. Its methods queue
/// requests on the character's own clock; [events] and [frames] stream what the runtime produces,
/// and [status] reads its properties and the animation names its catalog declares.
///
/// The assistant's width and height belong to the window that draws it, and its speed, popup commands
/// and pointer events (click, double click, drag) come in the window package, so none of those are
/// here. [speak] and [think] carry text only; any voice comes later.
class Character {
  final String name;

  final Future<CharacterCommandResponse> Function(CharacterCommand command)
  _send;
  final Future<CharacterStatusResponse> Function() _status;
  final Stream<CharacterEvent> _events;
  final Stream<CharacterFrameSignal> _frames;

  Character(this.name)
    : _send = ((command) => sendCharacterCommand(name, command)),
      _status = (() => fetchCharacterStatus(name)),
      _events = characterEvents(name),
      _frames = characterFrames(name);

  /// Entry point with an injected command sender, status reader and signal
  /// streams. The assistant child process feeds these from its IPC with the
  /// main process; tests feed them directly.
  Character.withStreams(
    this.name, {
    required Future<CharacterCommandResponse> Function(CharacterCommand command)
    send,
    required Future<CharacterStatusResponse> Function() status,
    required Stream<CharacterEvent> events,
    required Stream<CharacterFrameSignal> frames,
  }) : _send = send,
       _status = status,
       _events = events,
       _frames = frames;

  /// The character's events as they happen.
  Stream<CharacterEvent> get events => _events;

  /// The character's frames as its clock drives them.
  Stream<CharacterFrameSignal> get frames => _frames;

  /// Read the character's properties (visible, left, top, idleOn, state) and its animation names.
  Future<CharacterStatusResponse> status() => _status();

  /// Run an animation the character's own catalog declares.
  Future<CharacterRequest> play(String animation) =>
      _queue(CharacterCommandPlay(animation: animation));

  /// Say text (the bubble comes in a later package).
  Future<CharacterRequest> speak(String text) =>
      _queue(CharacterCommandSpeak(text: text));

  /// Think text (the bubble comes in a later package).
  Future<CharacterRequest> think(String text) =>
      _queue(CharacterCommandThink(text: text));

  /// Travel to a point, stepping and facing the way it goes. The assistant window
  /// measures the point from where the character rested when it opened and
  /// clamps the travel so neither the assistant nor its bubble leaves the screen.
  Future<CharacterRequest> moveTo(double x, double y) =>
      _queue(CharacterCommandMoveTo(x: x, y: y));

  /// Gesture toward a point without travelling: the character turns to face the
  /// point and reaches toward it. The point is measured the same way as
  /// [moveTo]'s.
  Future<CharacterRequest> gestureAt(double x, double y) =>
      _queue(CharacterCommandGestureAt(x: x, y: y));

  /// Hold the queue until [target] reaches a terminal state.
  Future<CharacterRequest> wait(CharacterRequest target) =>
      _queue(CharacterCommandWait(target: _u64(target.id)));

  /// Cancel one request.
  Future<void> stop(CharacterRequest request) =>
      _command(CharacterCommandStop(id: _u64(request.id)));

  /// Cancel every request of a kind, or every request when [filter] is null.
  Future<void> stopAll({CharacterRequestType? filter}) =>
      _command(CharacterCommandStopAll(filter: filter));

  /// Whether the character lives its idle life when the queue is empty.
  Future<void> setIdleOn(bool on) =>
      _command(CharacterCommandSetIdleOn(on: on));

  /// Switch the character's outfit/skin by name.
  Future<void> setSkin(String skin) =>
      _command(CharacterCommandSetSkin(skin: skin));

  /// Make the character visible.
  Future<void> show() => _command(const CharacterCommandShow());

  /// Hide the character.
  Future<void> hide() => _command(const CharacterCommandHide());

  Future<CharacterRequest> _queue(CharacterCommand command) async {
    final response = await _send(command);
    final id = response.requestId;
    if (id == null) {
      throw StateError('the character queued no request for $command');
    }
    return CharacterRequest(id.toInt());
  }

  Future<void> _command(CharacterCommand command) async {
    await _send(command);
  }
}

/// The collection of desktop assistants, in the shape of the Microsoft Agent Characters collection.
class Characters {
  final Future<CharacterCommandResponse> Function(
    String character,
    CharacterCommand command,
  )
  _send;

  Characters() : _send = sendCharacterCommand;

  /// Testable entry point with an injected command sender.
  @visibleForTesting
  Characters.withSender(this._send);

  /// Bring a character into the collection and return its handle.
  Future<Character> load(String name) async {
    await _send(name, const CharacterCommandLoad());
    return Character(name);
  }

  /// Take a character out of the collection.
  Future<void> unload(String name) async {
    await _send(name, const CharacterCommandUnload());
  }
}

Uint64 _u64(int value) => Uint64.fromBigInt(BigInt.from(value));