import 'dart:async';

import 'package:flutter/foundation.dart';
import 'package:rinf/rinf.dart';

import '../../bindings/bindings.dart';
import 'request_failure.dart';

/// How long the UI waits for the character host to answer a command or a status read.
const characterRequestTimeout = Duration(seconds: 30);

/// Tell a character to do something and wait for its reply, which carries the queued request's
/// handle (or null for a command that queues nothing).
Future<CharacterCommandResponse> sendCharacterCommand(
  String character,
  CharacterCommand command,
) => _sendCharacterCommand(
  character,
  command,
  responses: CharacterCommandResponse.rustSignalStream,
  sendRequest: (request) => request.sendSignalToRust(),
);

/// Testable entry point for [sendCharacterCommand] with injected signal streams.
@visibleForTesting
Future<CharacterCommandResponse> sendCharacterCommandWithStreams(
  String character,
  CharacterCommand command, {
  required Stream<RustSignalPack<CharacterCommandResponse>> responses,
  required Stream<RequestFailedResponse> failures,
  required void Function(CharacterCommandRequest request) sendRequest,
  Duration timeout = characterRequestTimeout,
}) => _sendCharacterCommand(
  character,
  command,
  responses: responses,
  failures: failures,
  sendRequest: sendRequest,
  timeout: timeout,
);

Future<CharacterCommandResponse> _sendCharacterCommand(
  String character,
  CharacterCommand command, {
  required Stream<RustSignalPack<CharacterCommandResponse>> responses,
  Stream<RequestFailedResponse>? failures,
  required void Function(CharacterCommandRequest request) sendRequest,
  Duration timeout = characterRequestTimeout,
}) async {
  final response = await awaitResponse(
    'CharacterCommandRequest',
    responses.where((event) => event.message.character == character),
    timeout: timeout,
    failures: failures,
    responseCallId: (response) => response.message.callId?.toInt(),
    send: (callId) => sendRequest(
      CharacterCommandRequest(
        character: character,
        command: command,
        callId: callId,
      ),
    ),
  );
  return response.message;
}

/// Read a character's properties and the animation names its catalog declares.
Future<CharacterStatusResponse> fetchCharacterStatus(String character) =>
    _fetchCharacterStatus(
      character,
      responses: CharacterStatusResponse.rustSignalStream,
      sendRequest: (request) => request.sendSignalToRust(),
    );

/// Testable entry point for [fetchCharacterStatus] with injected signal streams.
@visibleForTesting
Future<CharacterStatusResponse> fetchCharacterStatusWithStreams(
  String character, {
  required Stream<RustSignalPack<CharacterStatusResponse>> responses,
  required Stream<RequestFailedResponse> failures,
  required void Function(CharacterStatusRequest request) sendRequest,
  Duration timeout = characterRequestTimeout,
}) => _fetchCharacterStatus(
  character,
  responses: responses,
  failures: failures,
  sendRequest: sendRequest,
  timeout: timeout,
);

Future<CharacterStatusResponse> _fetchCharacterStatus(
  String character, {
  required Stream<RustSignalPack<CharacterStatusResponse>> responses,
  Stream<RequestFailedResponse>? failures,
  required void Function(CharacterStatusRequest request) sendRequest,
  Duration timeout = characterRequestTimeout,
}) async {
  final response = await awaitResponse(
    'CharacterStatusRequest',
    responses.where((event) => event.message.character == character),
    timeout: timeout,
    failures: failures,
    responseCallId: (response) => response.message.callId?.toInt(),
    send: (callId) =>
        sendRequest(CharacterStatusRequest(character: character, callId: callId)),
  );
  return response.message;
}

/// The events of one character, as they happen: request start and complete, state changes, and
/// the host's show and hide. The pointer events (click, double click, drag) belong to the window
/// package that draws the pet.
Stream<CharacterEvent> characterEvents(String character) =>
    CharacterEventSignal.rustSignalStream
        .where((signal) => signal.message.character == character)
        .map((signal) => signal.message.event);

/// The frames of one character, as its clock drives them: the pose to draw with the character's
/// place, state and visibility. The window package maps the place onto the screen.
Stream<CharacterFrameSignal> characterFrames(String character) =>
    CharacterFrameSignal.rustSignalStream
        .where((signal) => signal.message.character == character)
        .map((signal) => signal.message);