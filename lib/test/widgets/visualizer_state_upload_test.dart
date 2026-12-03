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
      packer.scheduleUpload(uploaded.complete, uniforms: first);
      // The packer keeps its own copy.
      first[kSceneFrameFloats] = 99;

      await uploaded.future;
      expect(await _firstStateFloat(packer.image!), 1);
      expect(packer.uniforms![kSceneFrameFloats], 1);

      // A later frame uploads; until it lands, the first frame's pair stays.
      uploaded = Completer<void>();
      packer.writeFrame(spectrum: const [], waveform: const [], customState: [3]);
      packer.scheduleUpload(uploaded.complete, uniforms: _uniforms(3));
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
    packer.scheduleUpload(first.complete, uniforms: _uniforms(1));

    // Frame 2 arrives while frame 1 uploads: it is kept, not dropped.
    packer.writeFrame(spectrum: const [], waveform: const [], customState: [2]);
    packer.scheduleUpload(second.complete, uniforms: _uniforms(2));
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
    packer.scheduleUpload(first.complete, uniforms: _uniforms(1));

    packer.writeFrame(spectrum: const [], waveform: const [], customState: [2]);
    packer.scheduleUpload(() {}, uniforms: _uniforms(2));
    packer.writeFrame(spectrum: const [], waveform: const [], customState: [3]);
    packer.scheduleUpload(last.complete, uniforms: _uniforms(3));

    await first.future;
    await last.future.timeout(const Duration(seconds: 5));
    expect(await _firstStateFloat(packer.image!), 3);
    expect(packer.uniforms![kSceneFrameFloats], 3);
  });
}