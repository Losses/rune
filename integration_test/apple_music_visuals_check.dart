import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:math' as math;
import 'dart:typed_data';

import 'package:flutter/foundation.dart' as foundation;
import 'package:path_provider_platform_interface/path_provider_platform_interface.dart';
import 'package:rune/bindings/bindings.dart';
import 'package:rune/constants/configurations.dart';
import 'package:rune/main.dart' as app;
import 'package:rune/utils/api/request_failure.dart';
import 'package:rune/utils/api/set_apple_music_visuals.dart';
import 'package:rune/utils/router/navigation.dart';
import 'package:rune/utils/settings_manager.dart';
import 'package:rune/utils/storage_key_manager.dart';

// Runs by hand on a Mac that is signed in to Apple Music, from a signed build with this file as
// its target. It plays the user's own tracks, and keeps Rune's data in a folder of its own.
//
// It starts Rune as usual and not in a widget test: the frame that a test draws before the app
// starts makes Flutter 3.50.1 crash as soon as the app sizes its window.
//
// RUNE_VISUALS_LIBRARIES: the `libraries.json` of a Rune whose open library is Apple Music
// RUNE_VISUALS_TRACKS:    ids of three or more tracks of that library, separated by commas
// RUNE_VISUALS_PHASE:     `playback`, `hold`, `denied`, `compare` or `lag`
// RUNE_VISUALS_MINUTES:   how long `hold` plays
// RUNE_VISUALS_SCENE:     the name of the scene that `compare` and `lag` show
//
// `compare` plays the first of the tracks from Apple Music and then from a file of the same song,
// which stands in the app's resources as `compare.m4a` and must be as long, and writes down what
// each frame of the visualizer was given. `lag` does so for the first track alone.

class _Paths extends PathProviderPlatform {
  _Paths(this.root);

  final String root;

  Future<String> _folder(String name) async =>
      (await Directory('$root/$name').create(recursive: true)).path;

  @override
  Future<String?> getApplicationDocumentsPath() => _folder('documents');
  @override
  Future<String?> getApplicationSupportPath() => _folder('support');
  @override
  Future<String?> getApplicationCachePath() => _folder('cache');
  @override
  Future<String?> getTemporaryPath() => _folder('temporary');
}

String _required(String name) {
  final value = Platform.environment[name];
  if (value == null || value.isEmpty) throw StateError('$name is required');
  return value;
}

/// What the app was told, the spectrum it was sent, and the scene that Rust drew.
class _Observer {
  _Observer() {
    AppleMusicVisualsChanged.rustSignalStream.listen((signal) {
      visuals = signal.message;
      log('visuals', {
        'state': visuals!.state.name,
        'available': visuals!.available,
      });
    });
    VisualizerInputsChanged.rustSignalStream.listen((signal) {
      inputs = signal.message.inputs;
      log('inputs', {'inputs': inputs!.name});
    });
    PlaybackStatus.rustSignalStream.listen((signal) {
      final before = status;
      status = signal.message;
      if (before?.state != status!.state ||
          before?.itemRequest != status!.itemRequest) {
        log('status', {'state': status!.state.name, 'index': status!.index});
      }
    });
    RealtimeFFT.rustSignalStream.listen((signal) {
      final value = signal.message.value;
      final moved =
          value.any((bin) => bin > 0.01) &&
          !foundation.listEquals(value, _spectrum);
      _spectrum = List.of(value);
      if (moved) movingFrames++;
    });
    VisualizerFrameSignal.rustSignalStream.listen((signal) {
      final frame = signal.message;
      final moved = !frame.isCoverWall && frame.energy != _energy;
      _energy = frame.energy;
      if (moved && frame.energy > 0.001) {
        sceneFrames++;
        if (writesFrames && frame.sceneName == wantedScene) soundingFrames++;
      }
      scene = frame.sceneName;
      if (writesFrames) {
        stdout.writeln(
          'FRAME ${jsonEncode({
            'us': DateTime.now().microsecondsSinceEpoch,
            'scene': frame.sceneName,
            'song': frame.songTime,
            'energy': frame.energy,
            'bass': frame.bass,
            'onset': frame.onset,
            'pulse': frame.beat,
            'bpm': frame.bpm,
            'spectrum': [for (final bin in frame.spectrum) (bin * 1000).round()],
          })}',
        );
      }
    });
  }

  final _clock = Stopwatch()..start();
  AppleMusicVisualsChanged? visuals;
  VisualizerInputs? inputs;
  PlaybackStatus? status;
  List<double> _spectrum = const [];
  int movingFrames = 0;
  double _energy = 0;
  bool writesFrames = false;

  /// Those among the written frames that show this scene and followed some
  /// sound.
  String? wantedScene;
  int soundingFrames = 0;

  /// The scene that Rust drew last.
  String? scene;

  /// Frames of a scene, not of the cover wall, that followed some sound.
  int sceneFrames = 0;

  AppleMusicVisualsState? get state => visuals?.state;
  bool get following =>
      state == AppleMusicVisualsState.following &&
      inputs == VisualizerInputs.full;
  bool get playing => status?.state == PlaybackState.playing;
  double get seconds => status?.progressSeconds ?? 0;

  void log(String event, [Map<String, Object?> data = const {}]) {
    stdout.writeln(
      'VISUALS ${jsonEncode({'at': _clock.elapsedMilliseconds, 'event': event, ...data})}',
    );
  }
}

class _Driver {
  _Driver(this.seen);

  final _Observer seen;

  Future<void> wait(Duration duration) => Future<void>.delayed(duration);

  Future<bool> reaches(
    bool Function() condition,
    Duration limit, {
    String? step,
  }) async {
    final watch = Stopwatch()..start();
    while (!condition() && watch.elapsed < limit) {
      await wait(const Duration(milliseconds: 50));
    }
    final reached = condition();
    if (step != null) {
      seen.log('step', {
        'step': step,
        'ok': reached,
        'ms': watch.elapsedMilliseconds,
        'seconds': seen.seconds,
        'state': seen.state?.name,
      });
    }
    return reached;
  }

  /// Notes a failure and goes on, so that one run shows everything.
  final failures = <String>[];
  Future<void> check(
    String step,
    bool Function() condition, [
    Duration limit = const Duration(seconds: 15),
  ]) async {
    if (!await reaches(condition, limit, step: step)) failures.add(step);
  }

  Future<int> framesIn(Duration duration) async {
    final before = seen.movingFrames;
    await wait(duration);
    return seen.movingFrames - before;
  }

  /// Whether the scene on screen moves with the sound while nothing else asks for it.
  Future<void> checkScene(String step) async {
    final before = seen.sceneFrames;
    await wait(const Duration(seconds: 3));
    final frames = seen.sceneFrames - before;
    seen.log('step', {
      'step': step,
      'ok': frames > 20,
      'frames': frames,
      'scene': seen.scene,
    });
    if (frames <= 20) failures.add(step);
  }

  Future<void> checkSpectrum(String step, {required bool moves}) async {
    final frames = await framesIn(const Duration(seconds: 3));
    final ok = moves ? frames > 20 : frames == 0;
    seen.log('step', {'step': step, 'ok': ok, 'frames': frames});
    if (!ok) failures.add(step);
  }

  Future<void> visuals(bool enabled) async {
    await SettingsManager().setValue(kAppleMusicVisualsKey, enabled);
    setAppleMusicVisuals(enabled);
  }

  /// Rune asks for no spectrum while its window has no focus, so this asks again and again.
  void spectrum(bool enabled) {
    void ask() =>
        SetRealtimeFFTEnabledRequest(enabled: enabled).sendSignalToRust();
    _spectrum?.cancel();
    _spectrum = Timer.periodic(const Duration(milliseconds: 500), (_) => ask());
    ask();
  }

  Timer? _spectrum;

  void volume(double volume) =>
      VolumeRequest(volume: volume).sendSignalToRust();

  void load(List<PlayingItemRef> items, PlaybackMode mode) =>
      LoadResolvedItemsRequest(
        items: items,
        startIndex: 0,
        mode: PlaylistOperateMode.replace,
        playbackMode: mode,
        play: LoadPlay.play,
      ).sendSignalToRust();
}

/// A minute of a quiet tone that swells, as a 16-bit mono WAV file.
Future<String> _localTrack(String folder) async {
  const rate = 44100;
  const samples = rate * 60;
  final bytes = ByteData(44 + samples * 2);
  void text(int at, String text) {
    for (final (index, unit) in text.codeUnits.indexed) {
      bytes.setUint8(at + index, unit);
    }
  }

  text(0, 'RIFF');
  bytes.setUint32(4, 36 + samples * 2, Endian.little);
  text(8, 'WAVEfmt ');
  bytes
    ..setUint32(16, 16, Endian.little)
    ..setUint16(20, 1, Endian.little)
    ..setUint16(22, 1, Endian.little)
    ..setUint32(24, rate, Endian.little)
    ..setUint32(28, rate * 2, Endian.little)
    ..setUint16(32, 2, Endian.little)
    ..setUint16(34, 16, Endian.little);
  text(36, 'data');
  bytes.setUint32(40, samples * 2, Endian.little);
  for (var i = 0; i < samples; i++) {
    final time = i / rate;
    final swell = 0.05 * (1 + math.sin(2 * math.pi * time));
    final pitch = 220 * (1 + (time.floor() % 5));
    bytes.setInt16(
      44 + i * 2,
      (32767 * swell * math.sin(2 * math.pi * pitch * time)).round(),
      Endian.little,
    );
  }
  final file = File('$folder/tone.wav');
  await file.writeAsBytes(bytes.buffer.asUint8List());
  return file.path;
}

Future<void> _playback(
  _Driver run,
  List<PlayingItemRefLibraryTrack> tracks,
  String folder,
) async {
  final seen = run.seen;
  await run.check('off: no inputs', () => seen.inputs == VisualizerInputs.none);
  await run.checkSpectrum('off: the spectrum stands still', moves: false);

  await run.visuals(true);
  await run.check(
    'on: follows',
    () => seen.following,
    const Duration(minutes: 3),
  );
  await run.checkSpectrum('on: the spectrum moves', moves: true);

  for (var round = 1; round <= 8; round++) {
    const PauseRequest().sendSignalToRust();
    await run.check(
      'pause $round: stops',
      () => seen.state == AppleMusicVisualsState.waiting,
    );
    await run.wait(const Duration(seconds: 1));
    await run.checkSpectrum('pause $round: stands still', moves: false);
    const PlayRequest().sendSignalToRust();
    await run.check('resume $round: follows', () => seen.following);
  }

  const SeekRequest(positionSeconds: 60).sendSignalToRust();
  await run.check(
    'seek: is there',
    () => seen.seconds >= 60 && seen.seconds < 75,
  );
  await run.check('seek: follows', () => seen.following);
  await run.checkSpectrum('seek: moves', moves: true);

  for (final (name, move) in [
    ('next', () => const NextRequest().sendSignalToRust()),
    ('previous', () => const PreviousRequest().sendSignalToRust()),
  ]) {
    final item = seen.status?.itemRequest;
    move();
    await run.check(
      '$name: another track',
      () => seen.status?.itemRequest != item && seen.seconds < 15,
    );
    await run.wait(const Duration(seconds: 3));
    await run.check('$name: follows', () => seen.following);
    await run.checkSpectrum('$name: moves', moves: true);
  }

  for (final volume in [0.5, 0.2, 0.05]) {
    run.volume(volume);
    await run.wait(const Duration(seconds: 1));
    await run.checkSpectrum('volume $volume: moves', moves: true);
  }
  run.volume(0);
  await run.wait(const Duration(seconds: 9));
  await run.check(
    'volume 0: is no missing permission',
    () => seen.state != AppleMusicVisualsState.noSound,
    Duration.zero,
  );
  run.volume(0.3);
  await run.wait(const Duration(seconds: 2));
  await run.check('volume back: follows', () => seen.following);

  // The visualizer alone keeps the capture going, and nothing without it does.
  $$replace('/cover_wall');
  await run.wait(const Duration(seconds: 6));
  run.spectrum(false);
  await run.wait(const Duration(seconds: 3));
  await run.check('scene alone: follows', () => seen.following, Duration.zero);
  await run.checkScene('scene alone: moves');
  $$replace('/library');
  await run.wait(const Duration(seconds: 2));
  run.spectrum(false);
  await run.check(
    'nothing shown: stops',
    () => seen.state == AppleMusicVisualsState.waiting,
  );
  run.spectrum(true);
  await run.check('spectrum back: follows', () => seen.following);

  // A file on its own can only be loaded while a library with files is open.
  final files = await Directory('$folder/music').create();
  final local = PlayingItemRefIndependentFile(
    path: await _localTrack(files.path),
  );
  final registered = await app.libraryRegistry.registerLocalFolder(
    files.path,
    'Visuals',
    LibraryInitializeMode.portable,
  );
  await app.libraryRegistry.open(registered.record!.recordId);
  run.load([local], PlaybackMode.sequential);
  await run.check(
    'local track: the capture stops',
    () =>
        seen.status?.itemRequest == local &&
        seen.playing &&
        seen.seconds > 1 &&
        seen.state == AppleMusicVisualsState.waiting &&
        seen.inputs == VisualizerInputs.full,
  );
  await run.checkSpectrum('local track: moves', moves: true);
  await app.libraryRegistry.open(tracks[0].libraryId);
  run.load(tracks, PlaybackMode.sequential);
  await run.check(
    'after a local track: another track',
    () => seen.status?.itemRequest == tracks[0] && seen.seconds > 1,
    const Duration(seconds: 30),
  );
  await run.check('after a local track: follows', () => seen.following);
  await run.checkSpectrum('after a local track: moves', moves: true);

  await run.visuals(false);
  await run.check(
    'off again: no inputs',
    () =>
        seen.state == AppleMusicVisualsState.off &&
        seen.inputs == VisualizerInputs.none,
  );
}

Future<void> _hold(_Driver run) async {
  final seen = run.seen;
  await run.visuals(true);
  await run.check('follows', () => seen.following, const Duration(minutes: 3));
  $$replace('/cover_wall');
  final minutes = int.parse(_required('RUNE_VISUALS_MINUTES'));
  final watch = Stopwatch()..start();
  var ticks = 0, moving = 0, still = 0, longestStill = 0;
  while (watch.elapsed < Duration(minutes: minutes)) {
    final scene = seen.sceneFrames;
    final frames = await run.framesIn(const Duration(seconds: 5));
    ticks++;
    if (frames > 20) {
      moving++;
      still = 0;
    } else {
      still++;
      longestStill = math.max(longestStill, still);
    }
    seen.log('hold', {
      'state': seen.state?.name,
      'playing': seen.playing,
      'index': seen.status?.index,
      'seconds': seen.seconds.round(),
      'frames': frames,
      'scene': seen.sceneFrames - scene,
      'mb': ProcessInfo.currentRss ~/ (1 << 20),
    });
  }
  // A gap between tracks or a silent passage takes less than 20 seconds.
  final ok = ticks > 0 && moving >= ticks * 0.95 && longestStill < 4;
  seen.log('step', {
    'step': 'hold',
    'ok': ok,
    'moving': moving,
    'ticks': ticks,
    'longestStill': longestStill,
  });
  if (!ok) run.failures.add('hold');
}

/// Plays the song from its start, long enough for a file to be analysed, and then a part of it that
/// is recorded.
Future<void> _comparePart(
  _Driver run,
  String name,
  PlayingItemRef item,
  VisualizerPresetEntry scene,
) async {
  final seen = run.seen;
  run.load([item], PlaybackMode.sequential);
  await run.check(
    '$name: plays',
    () => seen.status?.itemRequest == item && seen.playing && seen.seconds > 1,
    const Duration(seconds: 60),
  );
  LoadVisualizerPresetRequest(path: scene.path).sendSignalToRust();
  await run.wait(const Duration(seconds: 25));
  const SeekRequest(positionSeconds: 60).sendSignalToRust();
  await run.check('$name: is there', () => seen.seconds >= 60);
  await run.check('$name: shows the scene', () => seen.scene == scene.name);
  await run.wait(const Duration(seconds: 3));
  Map<String, Object?> mark() => {
    'part': name,
    'us': DateTime.now().microsecondsSinceEpoch,
    'seconds': seen.seconds,
    'state': seen.state?.name,
  };
  seen.log('begin', mark());
  seen.wantedScene = scene.name;
  final sounding = seen.soundingFrames;
  final start = seen.seconds;
  seen.writesFrames = true;
  await run.wait(const Duration(seconds: 45));
  seen.writesFrames = false;
  seen.log('end', mark());
  await run.check(
    '$name: wrote frames of the scene that follow the sound',
    () =>
        seen.soundingFrames - sounding > 20 &&
        seen.status?.itemRequest == item &&
        seen.seconds > start + 30,
    Duration.zero,
  );
  const PauseRequest().sendSignalToRust();
  await run.wait(const Duration(seconds: 2));
}

/// Has the visualizer show RUNE_VISUALS_SCENE and no other scene.
Future<VisualizerPresetEntry> _onlyScene(_Driver run) async {
  final seen = run.seen;
  final scenes = (await awaitResponse(
    'ListVisualizerPresetsRequest',
    ListVisualizerPresetsResponse.rustSignalStream,
    responseCallId: (response) => response.message.callId?.toInt(),
    send: (callId) =>
        ListVisualizerPresetsRequest(callId: callId).sendSignalToRust(),
  )).message.presets;
  seen.log('scenes', {for (final scene in scenes) scene.name: scene.path});
  final wanted = _required('RUNE_VISUALS_SCENE');
  final scene = scenes.firstWhere((scene) => scene.name == wanted);
  SetVisualizerScenesRequest(
    order: [scene.path],
    disabled: [
      for (final other in scenes)
        if (other.path != scene.path) other.path,
    ],
  ).sendSignalToRust();
  return scene;
}

/// Shows what the first track draws, to tell how far that runs behind its sound.
Future<void> _lag(_Driver run, PlayingItemRef track) async {
  final scene = await _onlyScene(run);
  await run.visuals(true);
  $$replace('/cover_wall');
  await _comparePart(run, 'apple', track, scene);
}

Future<void> _compare(_Driver run, PlayingItemRef track, String folder) async {
  final scene = await _onlyScene(run);
  await run.visuals(true);

  $$replace('/cover_wall');
  await _comparePart(run, 'apple', track, scene);
  final appleLength = run.seen.status?.duration;

  final files = await Directory('$folder/compare').create();
  final resources = File(Platform.resolvedExecutable).parent.parent.path;
  final file = await File(
    '$resources/Resources/compare.m4a',
  ).copy('${files.path}/compare.m4a');
  final registered = await app.libraryRegistry.registerLocalFolder(
    files.path,
    'Compare',
    LibraryInitializeMode.portable,
  );
  await app.libraryRegistry.open(registered.record!.recordId);
  await run.wait(const Duration(seconds: 2));
  $$replace('/cover_wall');
  await _comparePart(
    run,
    'file',
    PlayingItemRefIndependentFile(path: file.path),
    scene,
  );
  final fileLength = run.seen.status?.duration;
  run.seen.log('lengths', {'apple': appleLength, 'file': fileLength});
  await run.check(
    'compare.m4a is as long as the first track',
    () =>
        appleLength != null &&
        fileLength != null &&
        appleLength > 0 &&
        (appleLength - fileLength).abs() < 2,
    Duration.zero,
  );
}

Future<void> _denied(_Driver run) async {
  final seen = run.seen;
  await run.visuals(true);
  await run.check(
    'denied: says that no sound comes',
    () =>
        seen.state == AppleMusicVisualsState.noSound &&
        seen.inputs == VisualizerInputs.none,
    const Duration(minutes: 3),
  );
  $$replace('/settings/theme');
  // The user allows it now. It may take effect by itself, by turning the setting off and on, or
  // only after a restart.
  for (var attempt = 1; attempt <= 30; attempt++) {
    if (await run.reaches(() => seen.following, const Duration(seconds: 20))) {
      seen.log('step', {'step': 'allowed again', 'ok': true, 'try': attempt});
      return;
    }
    await run.visuals(false);
    await run.wait(const Duration(seconds: 1));
    await run.visuals(true);
  }
  run.failures.add('allowed again');
  seen.log('step', {'step': 'allowed again', 'ok': false});
}

Future<void> main() async {
  final root = await Directory.systemTemp.createTemp('rune-visuals');
  PathProviderPlatform.instance = _Paths(root.path);
  final documents = await PathProviderPlatform.instance
      .getApplicationDocumentsPath();
  final libraries = _required('RUNE_VISUALS_LIBRARIES');
  await File('$documents/libraries.json').writeAsString(libraries);
  final library =
      (jsonDecode(libraries) as Map<String, dynamic>)['last_open_record']
          as String;
  final tracks = [
    for (final track in _required('RUNE_VISUALS_TRACKS').split(','))
      PlayingItemRefLibraryTrack(libraryId: library, track: track),
  ];
  final phase = _required('RUNE_VISUALS_PHASE');
  // Rune does the same once it starts, and the settings are kept by this name.
  StorageKeyManager.initialize(null);
  // Without the cover wall the visualizer shows a scene, which needs the sound. Rune puts the
  // cover wall back on what looks like a first run, so there is an order too.
  await SettingsManager().setValue(kVisualizerScenesKey, ['app:cover-wall']);
  await SettingsManager().setValue(kVisualizerDisabledScenesKey, [
    'app:cover-wall',
  ]);

  final seen = _Observer();
  final run = _Driver(seen);
  app.main(const []);
  try {
    await run.check(
      'Apple Music can play',
      () => seen.visuals?.available ?? false,
      const Duration(seconds: 90),
    );
    if (run.failures.isEmpty) {
      await run.check(
        'the library is open',
        () => app.libraryRegistry.openRecordId == library,
        const Duration(seconds: 90),
      );
    }
    if (run.failures.isEmpty) {
      run.volume(0.3);
      run.spectrum(true);
    }
    if (run.failures.isEmpty && phase != 'compare' && phase != 'lag') {
      run.load(
        tracks,
        phase == 'playback' ? PlaybackMode.sequential : PlaybackMode.repeatAll,
      );
      await run.check(
        'plays',
        () => seen.playing && seen.seconds > 1,
        const Duration(seconds: 60),
      );
    }
    if (run.failures.isEmpty) {
      await switch (phase) {
        'playback' => _playback(run, tracks, root.path),
        'hold' => _hold(run),
        'denied' => _denied(run),
        'compare' => _compare(run, tracks[0], root.path),
        'lag' => _lag(run, tracks[0]),
        _ => throw StateError('Unknown phase $phase'),
      };
    }
  } on Object catch (error, stack) {
    run.failures.add('$error');
    seen.log('error', {'error': '$error', 'stack': '$stack'});
  } finally {
    const PauseRequest().sendSignalToRust();
    await run.wait(const Duration(seconds: 1));
    seen.log('done', {'failures': run.failures});
    await stdout.flush();
    await root.delete(recursive: true);
  }
  exit(run.failures.isEmpty ? 0 : 1);
}
