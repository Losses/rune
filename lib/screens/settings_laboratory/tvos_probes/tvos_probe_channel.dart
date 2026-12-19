import 'package:flutter/services.dart';

/// What the renderer can read after one call to
/// [TvosProbeChannel.publishInputs].
class TvosProbeInputs {
  const TvosProbeInputs({
    required this.session,
    required this.snapshotGeneration,
    required this.coversGeneration,
    required this.atlasDecoded,
  });

  /// The token of the inputs session the hub published for, which later
  /// calls for the same inputs name.
  final int session;

  /// The generation the renderer sees for the published snapshot.
  final int snapshotGeneration;

  /// The generation of the published covers, or 0 when the scene has none.
  final int coversGeneration;

  /// Whether the published library covers decoded into an atlas.
  final bool atlasDecoded;
}

/// The debug-only native side of the tvOS visualizer probes.
class TvosProbeChannel {
  /// Uses [channel], which a test replaces.
  const TvosProbeChannel([
    this.channel = const MethodChannel('rune_gl_texture/tvos_probe'),
  ]);

  /// The method channel the native probe helper listens on.
  final MethodChannel channel;

  /// Starts the native probe, which until then only answers its channel: it
  /// logs the hub symbol lookup and observes the application from here to
  /// [endSession]. Returns the session to end.
  Future<int> beginSession() async {
    final raw = await channel.invokeMapMethod<String, Object?>('beginSession');
    final session = (raw?['session'] as num?)?.toInt();
    if (session == null) {
      throw PlatformException(
        code: 'SESSION_NULL',
        message: 'beginSession returned no session',
      );
    }
    return session;
  }

  /// Ends [session], after which the native probe is inert again.
  Future<void> endSession(int session) =>
      channel.invokeMethod<void>('endSession', {'session': session});

  /// Registers a CPU-drawn test texture and returns its texture id.
  Future<int> createDebugTexture(int width, int height) async {
    final id = await channel.invokeMethod<int>('createDebugTexture', {
      'width': width,
      'height': height,
    });
    if (id == null) {
      throw PlatformException(
        code: 'CREATE_NULL',
        message: 'createDebugTexture returned no texture id',
      );
    }
    return id;
  }

  /// Changes the size of the frames the test texture draws from now on.
  Future<void> resizeDebugTexture(int textureId, int width, int height) =>
      channel.invokeMethod<void>('resizeDebugTexture', {
        'textureId': textureId,
        'width': width,
        'height': height,
      });

  /// Stops and unregisters the test texture.
  Future<void> disposeDebugTexture(int textureId) => channel.invokeMethod<void>(
    'disposeDebugTexture',
    {'textureId': textureId},
  );

  /// Publishes the renderer inputs of frame [frameIndex] of input set
  /// [variant] for [sceneId] at [tier].
  ///
  /// [session] is 0 for the first frame of a scene, which begins an inputs
  /// session, and [TvosProbeInputs.session] of that frame afterwards. The hub
  /// refuses a session that has ended.
  Future<TvosProbeInputs> publishInputs({
    required int session,
    required String sceneId,
    required int tier,
    required int variant,
    required int frameIndex,
  }) async {
    final raw = await channel
        .invokeMapMethod<String, Object?>('publishInputs', {
          'session': session,
          'sceneId': sceneId,
          'tier': tier,
          'variant': variant,
          'frameIndex': frameIndex,
        });
    return TvosProbeInputs(
      session: (raw?['session'] as num?)?.toInt() ?? 0,
      snapshotGeneration: (raw?['snapshotGeneration'] as num?)?.toInt() ?? 0,
      coversGeneration: (raw?['coversGeneration'] as num?)?.toInt() ?? 0,
      atlasDecoded: raw?['atlasDecoded'] == true,
    );
  }

  /// Removes the inputs the inputs session [session] published, so the
  /// renderer is back on its defaults. Returns false, having removed nothing,
  /// when [session] does not own the published inputs.
  Future<bool> clearInputs(int session) async =>
      await channel.invokeMethod<bool>('clearInputs', {'session': session}) ??
      false;

  /// Writes [text] to the native log, where the texture events are, so a run
  /// can be read in one place.
  Future<void> mark(String text) =>
      channel.invokeMethod<void>('mark', {'text': text});
}
