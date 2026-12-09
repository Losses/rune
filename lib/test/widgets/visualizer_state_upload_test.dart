import 'dart:async';
import 'dart:typed_data';
import 'dart:ui' as ui;

import 'package:flutter_test/flutter_test.dart';
import 'package:rune/widgets/visualizer/engine/scene_uniforms.dart';
import 'package:rune/widgets/visualizer/engine/state_packer.dart';

/// The first state float the packer's current image holds.
Future<double> _firstStateFloat(ui.Image image) async {
  final rgba = (await image.toByteData(format: ui.ImageByteFormat.rawRgba))!;
  return StatePacker.unpackCell(rgba.buffer.asUint8List(), 0, kStateDataStartRow);
}

/// A uniform block whose first `uHead` float, the scenes' first state float,
/// is [state].
Float32List _uniforms(double state) =>
    Float32List(kSceneFrameFloats + kSceneHeadFloats)
      ..[kSceneFrameFloats] = state;

/// A 2x2 CPU surface whose every pixel is grey [shade].
Uint8List _surfaceBytes(int shade) {
  final bytes = Uint8List(2 * 2 * 4);
  for (var i = 0; i < bytes.length; i += 4) {
    bytes[i] = shade;
    bytes[i + 1] = shade;
    bytes[i + 2] = shade;
    bytes[i + 3] = 255;
  }
  return bytes;
}

Future<int> _surfaceShade(ui.Image image) async {
  final rgba = (await image.toByteData(format: ui.ImageByteFormat.rawRgba))!;
  return rgba.buffer.asUint8List()[0];
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  // Scene shaders read the leading state floats (cameras, rows) from uniforms
  // and the rest (tile lists, object tables) from the state texture. The
  // texture reaches the GPU a frame or more late: had the renderer bound the
  // latest frame's uniforms with an older texture, a camera cut would draw the
  // new camera over the old frame's lists for a frame, a flash every few
  // seconds on T0.
  test(
    'the uniforms the packer gives went with the frame its image holds',
    () async {
      final packer = StatePacker();
      addTearDown(packer.dispose);

      var uploaded = Completer<void>();
      packer.writeFrame(spectrum: const [], waveform: const [], customState: [1]);
      final first = _uniforms(1);
      packer.scheduleUpload(
        uploaded.complete,
        uniforms: first,
        sceneId: 'scene_a',
      );
      // The packer keeps its own copy.
      first[kSceneFrameFloats] = 99;

      await uploaded.future;
      expect(await _firstStateFloat(packer.image!), 1);
      expect(packer.uniforms![kSceneFrameFloats], 1);

      // A later frame uploads; until it lands, the first frame's pair stays.
      uploaded = Completer<void>();
      packer.writeFrame(spectrum: const [], waveform: const [], customState: [3]);
      packer.scheduleUpload(
        uploaded.complete,
        uniforms: _uniforms(3),
        sceneId: 'scene_a',
      );
      expect(packer.uniforms![kSceneFrameFloats], 1);
      await uploaded.future;
      expect(await _firstStateFloat(packer.image!), 3);
      expect(packer.uniforms![kSceneFrameFloats], 3);
    },
  );

  // A frame written while an upload is in flight used to be dropped: the next
  // frame re-rendered the same stale texture until another signal arrived, a
  // visible hitch while the GPU sat idle. Now the latest pending frame uploads
  // the moment the in-flight one lands.
  test('a frame written mid-upload uploads as soon as it lands', () async {
    final packer = StatePacker();
    addTearDown(packer.dispose);

    final first = Completer<void>();
    final second = Completer<void>();
    packer.writeFrame(spectrum: const [], waveform: const [], customState: [1]);
    packer.scheduleUpload(
      first.complete,
      uniforms: _uniforms(1),
      sceneId: 'scene_a',
    );

    // Frame 2 arrives while frame 1 uploads: it is kept, not dropped.
    packer.writeFrame(spectrum: const [], waveform: const [], customState: [2]);
    packer.scheduleUpload(
      second.complete,
      uniforms: _uniforms(2),
      sceneId: 'scene_a',
    );
    expect(packer.uniforms, isNull);

    await first.future;
    expect(await _firstStateFloat(packer.image!), 1);
    expect(packer.uniforms![kSceneFrameFloats], 1);

    // Frame 2 follows on its own, without another write or signal.
    await second.future.timeout(const Duration(seconds: 5));
    expect(await _firstStateFloat(packer.image!), 2);
    expect(packer.uniforms![kSceneFrameFloats], 2);
  });

  // Several frames written during one upload coalesce into the newest: the
  // packer carries the latest state, not a backlog of every frame.
  test('frames written mid-upload coalesce into the newest', () async {
    final packer = StatePacker();
    addTearDown(packer.dispose);

    final first = Completer<void>();
    final last = Completer<void>();
    packer.writeFrame(spectrum: const [], waveform: const [], customState: [1]);
    packer.scheduleUpload(
      first.complete,
      uniforms: _uniforms(1),
      sceneId: 'scene_a',
    );

    packer.writeFrame(spectrum: const [], waveform: const [], customState: [2]);
    packer.scheduleUpload(() {}, uniforms: _uniforms(2), sceneId: 'scene_a');
    packer.writeFrame(spectrum: const [], waveform: const [], customState: [3]);
    packer.scheduleUpload(
      last.complete,
      uniforms: _uniforms(3),
      sceneId: 'scene_a',
    );

    await first.future;
    await last.future.timeout(const Duration(seconds: 5));
    expect(await _firstStateFloat(packer.image!), 3);
    expect(packer.uniforms![kSceneFrameFloats], 3);
  });

  // A scene no active pass reads uState for (City Craft) uploads only its CPU
  // surface: no state bytes packed, no state texture decoded, and the surface
  // lands in the same instant as the uniforms of its frame.
  test('a surface-only upload pairs the surface with its uniforms', () async {
    final packer = StatePacker();
    addTearDown(packer.dispose);

    final uploaded = Completer<void>();
    packer.scheduleSurfaceUpload(
      uploaded.complete,
      uniforms: _uniforms(7),
      sceneId: 'city_craft',
      surfaceBytes: _surfaceBytes(11),
      surfaceWidth: 2,
      surfaceHeight: 2,
    );
    expect(packer.uniforms, isNull);
    await uploaded.future;
    expect(packer.image, isNull);
    expect(await _surfaceShade(packer.surfaceImage!), 11);
    expect(packer.uniforms![kSceneFrameFloats], 7);
    expect(packer.debugFramesWritten, 0);
    expect(packer.debugStateUploads, 0);
    expect(packer.debugSurfaceUploads, 1);
  });

  test('a surface-only frame written mid-upload uploads as soon as it lands', () async {
    final packer = StatePacker();
    addTearDown(packer.dispose);

    final first = Completer<void>();
    final second = Completer<void>();
    packer.scheduleSurfaceUpload(
      first.complete,
      uniforms: _uniforms(1),
      sceneId: 'city_craft',
      surfaceBytes: _surfaceBytes(11),
      surfaceWidth: 2,
      surfaceHeight: 2,
    );
    packer.scheduleSurfaceUpload(
      second.complete,
      uniforms: _uniforms(2),
      sceneId: 'city_craft',
      surfaceBytes: _surfaceBytes(22),
      surfaceWidth: 2,
      surfaceHeight: 2,
    );
    expect(packer.uniforms, isNull);

    await first.future;
    expect(await _surfaceShade(packer.surfaceImage!), 11);
    expect(packer.uniforms![kSceneFrameFloats], 1);

    await second.future.timeout(const Duration(seconds: 5));
    expect(await _surfaceShade(packer.surfaceImage!), 22);
    expect(packer.uniforms![kSceneFrameFloats], 2);
    expect(packer.debugStateUploads, 0);
    expect(packer.debugSurfaceUploads, 2);
  });

  test('a surface-only upload retires the state texture of the scene before it', () async {
    final packer = StatePacker();
    addTearDown(packer.dispose);

    final stateUploaded = Completer<void>();
    packer.writeFrame(spectrum: const [], waveform: const [], customState: [1]);
    packer.scheduleUpload(
      stateUploaded.complete,
      uniforms: _uniforms(1),
      sceneId: 'armillary',
    );
    await stateUploaded.future;
    expect(packer.image, isNotNull);

    final surfaceUploaded = Completer<void>();
    packer.scheduleSurfaceUpload(
      surfaceUploaded.complete,
      uniforms: _uniforms(2),
      sceneId: 'city_craft',
      surfaceBytes: _surfaceBytes(33),
      surfaceWidth: 2,
      surfaceHeight: 2,
    );
    await surfaceUploaded.future;
    expect(packer.image, isNull);
    expect(await _surfaceShade(packer.surfaceImage!), 33);
    expect(packer.uniforms![kSceneFrameFloats], 2);
  });

  // A frame with no CPU surface (the signal carries none) still lands its
  // uniforms, so a surface-only scene is not stuck waiting for a texture.
  test('a surface-only upload with no surface still lands its uniforms', () async {
    final packer = StatePacker();
    addTearDown(packer.dispose);

    final uploaded = Completer<void>();
    packer.scheduleSurfaceUpload(
      uploaded.complete,
      uniforms: _uniforms(5),
      sceneId: 'city_craft',
    );
    await uploaded.future.timeout(const Duration(seconds: 5));
    expect(packer.image, isNull);
    expect(packer.surfaceImage, isNull);
    expect(packer.uniforms![kSceneFrameFloats], 5);
    expect(packer.debugStateUploads, 0);
    expect(packer.debugSurfaceUploads, 0);
  });

  test('sceneId promotes atomically with state, surface, and uniforms', () async {
    final packer = StatePacker();
    addTearDown(packer.dispose);

    expect(packer.sceneId, isNull);

    final first = Completer<void>();
    packer.writeFrame(spectrum: const [], waveform: const [], customState: [1]);
    packer.scheduleUpload(
      first.complete,
      uniforms: _uniforms(1),
      sceneId: 'armillary',
    );
    expect(packer.sceneId, isNull);

    await first.future;
    expect(packer.sceneId, 'armillary');
    expect(packer.uniforms![kSceneFrameFloats], 1);

    // Queue a different scene while an upload is in flight; sceneId stays on
    // the previous scene until the new scene's upload lands.
    final second = Completer<void>();
    final third = Completer<void>();
    packer.writeFrame(spectrum: const [], waveform: const [], customState: [2]);
    packer.scheduleUpload(
      second.complete,
      uniforms: _uniforms(2),
      sceneId: 'torii_sea',
    );
    packer.scheduleSurfaceUpload(
      third.complete,
      uniforms: _uniforms(3),
      sceneId: 'city_craft',
      surfaceBytes: _surfaceBytes(44),
      surfaceWidth: 2,
      surfaceHeight: 2,
    );
    expect(packer.sceneId, 'armillary');

    await second.future;
    expect(packer.sceneId, 'torii_sea');
    expect(packer.uniforms![kSceneFrameFloats], 2);

    await third.future.timeout(const Duration(seconds: 5));
    expect(packer.sceneId, 'city_craft');
    expect(packer.image, isNull);
    expect(await _surfaceShade(packer.surfaceImage!), 44);
    expect(packer.uniforms![kSceneFrameFloats], 3);
  });

  test('writeFrame zeroes trailing custom-state floats from a longer scene', () async {
    final packer = StatePacker();
    addTearDown(packer.dispose);

    final first = Completer<void>();
    packer.writeFrame(
      spectrum: const [],
      waveform: const [],
      customState: List<double>.filled(10, 42.0),
    );
    packer.scheduleUpload(
      first.complete,
      uniforms: _uniforms(1),
      sceneId: 'long_scene',
    );
    await first.future;

    final second = Completer<void>();
    packer.writeFrame(
      spectrum: const [],
      waveform: const [],
      customState: const [7.0, 8.0],
    );
    packer.scheduleUpload(
      second.complete,
      uniforms: _uniforms(2),
      sceneId: 'short_scene',
    );
    await second.future;

    final rgba = (await packer.image!.toByteData(
      format: ui.ImageByteFormat.rawRgba,
    ))!;
    final bytes = rgba.buffer.asUint8List();
    expect(StatePacker.unpackCell(bytes, 0, kStateDataStartRow), 7.0);
    expect(StatePacker.unpackCell(bytes, 1, kStateDataStartRow), 8.0);
    for (var col = 2; col < 10; col++) {
      expect(
        StatePacker.unpackCell(bytes, col, kStateDataStartRow),
        0.0,
        reason: 'stale custom-state float leaked at column $col',
      );
    }
  });

  test(
    'clearVisualState invalidates uploaded state and discards in-flight uploads',
    () async {
      final packer = StatePacker();
      addTearDown(packer.dispose);

      final first = Completer<void>();
      packer.writeFrame(spectrum: const [], waveform: const [], customState: [1]);
      packer.scheduleUpload(
        first.complete,
        uniforms: _uniforms(1),
        sceneId: 'armillary',
      );
      await first.future;
      expect(packer.sceneId, 'armillary');
      expect(packer.image, isNotNull);

      // Kick off a second upload and immediately clear visual state (Cover Wall).
      var staleCallbackFired = false;
      packer.writeFrame(spectrum: const [], waveform: const [], customState: [2]);
      packer.scheduleUpload(
        () => staleCallbackFired = true,
        uniforms: _uniforms(2),
        sceneId: 'armillary',
      );
      packer.clearVisualState();
      expect(packer.sceneId, isNull);
      expect(packer.image, isNull);
      expect(packer.uniforms, isNull);

      // Let the discarded in-flight decode finish; it must not repopulate state.
      await Future<void>.delayed(const Duration(milliseconds: 50));
      expect(staleCallbackFired, isFalse);
      expect(packer.sceneId, isNull);
      expect(packer.image, isNull);
      expect(packer.uniforms, isNull);

      // Returning to the same scene afterward uploads cleanly.
      final resumed = Completer<void>();
      packer.writeFrame(spectrum: const [], waveform: const [], customState: [9]);
      packer.scheduleUpload(
        resumed.complete,
        uniforms: _uniforms(9),
        sceneId: 'armillary',
      );
      await resumed.future;
      expect(packer.sceneId, 'armillary');
      expect(await _firstStateFloat(packer.image!), 9);
    },
  );
}