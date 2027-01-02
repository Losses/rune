import 'dart:async';
import 'dart:typed_data';
import 'dart:ui' show Tristate;

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:rune_gl_texture/rune_gl_texture.dart';

import '../../bindings/bindings.dart';
import '../../providers/responsive_providers.dart';
import '../../screens/lyrics/widgets/lyric_display.dart';
import '../../screens/lyrics/widgets/lyric_line.dart';
import '../../screens/lyrics/widgets/lyrics_backdrop.dart';
import '../../screens/lyrics/widgets/native_lyrics_surface.dart';
import '../../widgets/cover_wall_background/gradient_container.dart';
import '../../widgets/cover_wall_background/unified_cover_wall_gl_surface.dart';

class _Desktop extends ChangeNotifier implements ResponsiveProvider {
  @override
  bool smallerOrEqualTo(DeviceType deviceType, [bool autoOrientation = true]) =>
      false;

  @override
  DeviceType getActiveDeviceType(List<DeviceType> deviceTypes) =>
      DeviceType.desktop;

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

class _FakeGlController extends RuneGlTextureController {
  _FakeGlController({this.throwOnCreate, this.createGate});

  final Object? throwOnCreate;
  final Completer<int>? createGate;
  int? _fakeTextureId;
  bool _fakeDisposed = false;
  String? lastScene;
  final List<int> uploadedLineIds = [];
  final List<Uint8List> sentFrames = [];
  int clearCalls = 0;
  int resizeCalls = 0;
  int setOverlayCalls = 0;
  bool? lastOverlayEnabled;
  RuneGlCoverWallParams? lastCoverWallParams;
  int clearCoverWallTexCalls = 0;
  int markFrameCalls = 0;
  int setPausedCalls = 0;
  bool? lastPaused;
  int createCalls = 0;
  int disposeCalls = 0;

  @override
  int? get textureId => _fakeTextureId;

  @override
  bool get isDisposed => _fakeDisposed;

  @override
  Future<int> create({
    required int width,
    required int height,
    required String shaderDir,
    required String assetDir,
    String? cacheDir,
    String sceneId = 'growth',
  }) async {
    createCalls++;
    if (throwOnCreate != null) {
      throw throwOnCreate!;
    }
    final id = createGate != null ? await createGate!.future : 42;
    _fakeTextureId = id;
    lastScene = sceneId;
    return id;
  }

  @override
  Future<void> resize(int width, int height) async {
    resizeCalls++;
  }

  @override
  Future<void> setScene(String sceneId) async {
    lastScene = sceneId;
  }

  @override
  Future<void> markFrameAvailable() async {
    markFrameCalls++;
  }

  @override
  Future<void> setPaused(bool paused) async {
    setPausedCalls++;
    lastPaused = paused;
  }

  @override
  Future<bool> setLyricsOverlayEnabled(bool enabled) async {
    setOverlayCalls++;
    lastOverlayEnabled = enabled;
    return true;
  }

  @override
  Future<bool> setCoverWallParams(RuneGlCoverWallParams params) async {
    lastCoverWallParams = params;
    return true;
  }

  @override
  Future<bool> clearCoverWallTexture() async {
    clearCoverWallTexCalls++;
    return true;
  }

  @override
  Future<bool> uploadLyricLine({
    required int lineId,
    required int width,
    required int height,
    required Uint8List rgba,
  }) async {
    uploadedLineIds.add(lineId);
    return true;
  }

  @override
  Future<bool> removeLyricLine(int lineId) async => true;

  @override
  Future<bool> clearLyricLines() async {
    clearCalls++;
    return true;
  }

  @override
  Future<bool> setLyricFrame(Uint8List frameBytes) async {
    sentFrames.add(frameBytes);
    return true;
  }

  @override
  Future<void> dispose() async {
    disposeCalls++;
    _fakeDisposed = true;
    _fakeTextureId = null;
  }
}

void main() {
  tearDown(() => UnifiedCoverWallGlSurface.debugResetSharedLease());

  test('encodeLyricGlFrame matches Rust binary layout byte-for-byte', () {
    final lines = [
      const LyricGlLinePayload(
        lineId: 7,
        x: 120.0,
        y: 420.5,
        width: 600.0,
        height: 84.0,
        blurSigma: 0.0,
        glowStrength: 2.5,
        opacity: 0.9,
        baseAlpha: 0.35,
        highlightAlpha: 1.0,
        flags: 0,
        wordOffset: 0,
        wordCount: 2,
      ),
      const LyricGlLinePayload(
        lineId: 8,
        x: 120.0,
        y: 520.0,
        width: 480.0,
        height: 84.0,
        blurSigma: 3.0,
        glowStrength: 0.0,
        opacity: 1.0,
        baseAlpha: 0.25,
        highlightAlpha: 0.25,
        flags: kLyricGlFlagWholeLine,
        wordOffset: 2,
        wordCount: 0,
      ),
    ];
    final words = [
      const LyricGlWordPayload(x: 0.0, y: 0.0, w: 180.0, h: 84.0, progress: 1.0),
      const LyricGlWordPayload(
        x: 190.0,
        y: 0.0,
        w: 210.0,
        h: 84.0,
        progress: 0.42,
      ),
    ];

    final bytes = encodeLyricGlFrame(
      dpr: 2.75,
      fadeFraction: 0.30,
      lines: lines,
      words: words,
    );

    expect(
      bytes.length,
      kLyricGlHeaderBytes + 2 * kLyricGlLineBytes + 2 * kLyricGlWordBytes,
    );
    expect(kLyricGlHeaderBytes, 20);
    expect(kLyricGlLineBytes, 52);
    expect(kLyricGlWordBytes, 20);
    expect(kLyricGlMaxCachedLines, 24);

    final data = ByteData.sublistView(bytes);
    // Header
    expect(data.getUint32(0, Endian.little), 1);
    expect(data.getFloat32(4, Endian.little), closeTo(2.75, 1e-6));
    expect(data.getFloat32(8, Endian.little), closeTo(0.30, 1e-6));
    expect(data.getUint32(12, Endian.little), 2);
    expect(data.getUint32(16, Endian.little), 2);

    // Line 0
    const l0 = kLyricGlHeaderBytes;
    expect(data.getUint32(l0 + 0, Endian.little), 7);
    expect(data.getFloat32(l0 + 4, Endian.little), closeTo(120.0, 1e-6));
    expect(data.getFloat32(l0 + 8, Endian.little), closeTo(420.5, 1e-6));
    expect(data.getFloat32(l0 + 12, Endian.little), closeTo(600.0, 1e-6));
    expect(data.getFloat32(l0 + 16, Endian.little), closeTo(84.0, 1e-6));
    expect(data.getFloat32(l0 + 20, Endian.little), closeTo(0.0, 1e-6));
    expect(data.getFloat32(l0 + 24, Endian.little), closeTo(2.5, 1e-6));
    expect(data.getFloat32(l0 + 28, Endian.little), closeTo(0.9, 1e-6));
    expect(data.getFloat32(l0 + 32, Endian.little), closeTo(0.35, 1e-6));
    expect(data.getFloat32(l0 + 36, Endian.little), closeTo(1.0, 1e-6));
    expect(data.getUint32(l0 + 40, Endian.little), 0);
    expect(data.getUint32(l0 + 44, Endian.little), 0);
    expect(data.getUint32(l0 + 48, Endian.little), 2);

    // Line 1
    const l1 = kLyricGlHeaderBytes + kLyricGlLineBytes;
    expect(data.getUint32(l1 + 0, Endian.little), 8);
    expect(data.getUint32(l1 + 40, Endian.little), kLyricGlFlagWholeLine);
    expect(data.getUint32(l1 + 44, Endian.little), 2);
    expect(data.getUint32(l1 + 48, Endian.little), 0);

    // Words
    const w0 = kLyricGlHeaderBytes + 2 * kLyricGlLineBytes;
    expect(data.getFloat32(w0 + 0, Endian.little), closeTo(0.0, 1e-6));
    expect(data.getFloat32(w0 + 8, Endian.little), closeTo(180.0, 1e-6));
    expect(data.getFloat32(w0 + 16, Endian.little), closeTo(1.0, 1e-6));

    const w1 = w0 + kLyricGlWordBytes;
    expect(data.getFloat32(w1 + 0, Endian.little), closeTo(190.0, 1e-6));
    expect(data.getFloat32(w1 + 8, Endian.little), closeTo(210.0, 1e-6));
    expect(data.getFloat32(w1 + 16, Endian.little), closeTo(0.42, 1e-6));
  });

  testWidgets(
    'native GL overlay exposes Semantics and mounts zero LyricLine/ImageFiltered/ShaderMask',
    (tester) async {
      final semanticsHandle = tester.ensureSemantics();
      try {
        final fakeController = _FakeGlController();
        final interpolated = ValueNotifier<double>(1500.0);
        addTearDown(interpolated.dispose);

        final lyrics = [
          LyricContentLine(
            startTime: 0,
            endTime: 3000,
            sections: [
              LyricContentLineSection(
                startTime: 0,
                endTime: 1500,
                content: 'Hello ',
              ),
              LyricContentLineSection(
                startTime: 1500,
                endTime: 3000,
                content: 'world',
              ),
            ],
          ),
          LyricContentLine(
            startTime: 3000,
            endTime: 6000,
            sections: [
              LyricContentLineSection(
                startTime: 3000,
                endTime: 6000,
                content: 'Second line',
              ),
            ],
          ),
        ];

        await tester.pumpWidget(
          FluentApp(
            home: ChangeNotifierProvider<ResponsiveProvider>.value(
              value: _Desktop(),
              child: SizedBox(
                width: 800,
                height: 600,
                child: LyricsDisplay(
                  lyrics: lyrics,
                  currentTimeMilliseconds: 1500,
                  activeLines: const [0],
                  interpolatedTime: interpolated,
                  enableNativeGl: true,
                  glControllerFactory: () => fakeController,
                ),
              ),
            ),
          ),
        );

        // Flush post-frame native GL initialization.
        await tester.pump();
        await tester.pump(const Duration(milliseconds: 50));

        expect(fakeController.lastScene, 'lyrics');
        expect(find.byType(NativeLyricsSurface), findsOneWidget);
        expect(find.byType(Texture), findsOneWidget);
        expect(find.byType(LyricLine), findsNothing);
        expect(find.byType(ImageFiltered), findsNothing);
        expect(find.byType(ShaderMask), findsNothing);
        expect(find.byType(Tooltip), findsNothing);

        final firstLineSemantics = find.bySemanticsLabel('Hello world');
        expect(firstLineSemantics, findsOneWidget);
        final node = tester.getSemantics(firstLineSemantics);
        expect(node.label, 'Hello world');
        expect(node.flagsCollection.isSelected, Tristate.isTrue);

        final secondLineSemantics = find.bySemanticsLabel('Second line');
        expect(secondLineSemantics, findsOneWidget);
        expect(
          tester.getSemantics(secondLineSemantics).flagsCollection.isSelected,
          isNot(Tristate.isTrue),
        );

        // Tapping the transparent overlay triggers seek handler cleanly.
        await tester.tap(secondLineSemantics);
        await tester.pump();
        expect(tester.takeException(), isNull);
      } finally {
        semanticsHandle.dispose();
      }
    },
  );

  test('lights a line with more words than it can hold as a whole', () {
    LyricContentLine line(int words) => LyricContentLine(
      startTime: 0,
      endTime: words,
      sections: [
        for (var i = 0; i < words; i++)
          LyricContentLineSection(startTime: i, endTime: i + 1, content: '字'),
      ],
    );

    expect(isWordTimedLyricGlLine(line(1)), isFalse);
    expect(isWordTimedLyricGlLine(line(2)), isTrue);
    expect(isWordTimedLyricGlLine(line(kLyricGlMaxWordsPerLine)), isTrue);
    expect(isWordTimedLyricGlLine(line(kLyricGlMaxWordsPerLine + 1)), isFalse);
  });

  testWidgets('has no native surface over a scene, which has its own', (
    tester,
  ) async {
    final interpolated = ValueNotifier<double>(1000.0);
    addTearDown(interpolated.dispose);
    final controllers = <_FakeGlController>[];
    Future<void> show({required bool scene, bool wall = false}) async {
      await tester.pumpWidget(
        FluentApp(
          home: ChangeNotifierProvider<ResponsiveProvider>(
            create: (_) => _Desktop(),
            child: LyricsSceneScope(
              showing: scene,
              drawsLyrics: false,
              child: UnifiedCoverWallGlScope(
                handle: null,
                isInitializing: wall,
                child: LyricsDisplay(
                  lyrics: [
                    LyricContentLine(
                      startTime: 0,
                      endTime: 3000,
                      sections: [
                        LyricContentLineSection(
                          startTime: 0,
                          endTime: 3000,
                          content: 'Line',
                        ),
                      ],
                    ),
                  ],
                  currentTimeMilliseconds: 1000,
                  activeLines: const [0],
                  interpolatedTime: interpolated,
                  enableNativeGl: true,
                  glControllerFactory: () {
                    controllers.add(_FakeGlController());
                    return controllers.last;
                  },
                ),
              ),
            ),
          ),
        ),
      );
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 50));
    }

    await show(scene: true);
    expect(controllers, isEmpty);
    expect(find.byType(LyricLine), findsOneWidget);

    // The covers come back, and their surface takes a moment.
    await show(scene: false, wall: true);
    expect(controllers, isEmpty);
    expect(find.byType(LyricLine), findsOneWidget);

    await show(scene: false);
    expect(controllers, hasLength(1));
    expect(find.byType(NativeLyricsSurface), findsOneWidget);

    await show(scene: true);
    expect(controllers.single.isDisposed, isTrue);
    expect(find.byType(NativeLyricsSurface), findsNothing);
    expect(find.byType(LyricLine), findsOneWidget);
  });

  testWidgets(
    'falls back to Flutter LyricLine when native GL channel throws MissingPluginException',
    (tester) async {
      final interpolated = ValueNotifier<double>(1000.0);
      addTearDown(interpolated.dispose);

      final lyrics = [
        LyricContentLine(
          startTime: 0,
          endTime: 3000,
          sections: [
            LyricContentLineSection(
              startTime: 0,
              endTime: 3000,
              content: 'Fallback lyric line',
            ),
          ],
        ),
      ];

      await tester.pumpWidget(
        FluentApp(
          home: ChangeNotifierProvider<ResponsiveProvider>.value(
            value: _Desktop(),
            child: SizedBox(
              width: 800,
              height: 600,
              child: LyricsDisplay(
                lyrics: lyrics,
                currentTimeMilliseconds: 1000,
                activeLines: const [0],
                interpolatedTime: interpolated,
                enableNativeGl: true,
                glControllerFactory: () => _FakeGlController(
                  throwOnCreate: MissingPluginException('not implemented'),
                ),
              ),
            ),
          ),
        ),
      );

      await tester.pump();
      await tester.pump(const Duration(milliseconds: 50));

      expect(find.byType(NativeLyricsSurface), findsNothing);
      expect(find.byType(LyricLine), findsOneWidget);
      expect(find.text('Fallback lyric line'), findsWidgets);
    },
  );

  test('computeTightLyricLinePhysWidth hugs text run and clamps to viewport', () {
    // Short line: 100 + 32 padding = 132 logical -> 396 px at 3x DPR (vs 1080).
    expect(
      computeTightLyricLinePhysWidth(
        maxRunWidth: 100.0,
        maxWidth: 360.0,
        dpr: 3.0,
      ),
      396,
    );
    // Wide line clamped to maxWidth.
    expect(
      computeTightLyricLinePhysWidth(
        maxRunWidth: 500.0,
        maxWidth: 360.0,
        dpr: 3.0,
      ),
      1080,
    );
    // Tiny/empty run still produces valid >= 2px dimension.
    expect(
      computeTightLyricLinePhysWidth(
        maxRunWidth: 0.0,
        maxWidth: 360.0,
        dpr: 1.0,
      ),
      32,
    );
  });

  test('buildCoverWallGlParams maps GradientContainer and scrim defaults 1:1', () {
    const primary = Color.fromARGB(255, 51, 102, 204);
    const secondary = Color.fromARGB(255, 13, 31, 64);
    const shadow = Colors.black;
    const bg = Colors.black;

    final params = buildCoverWallGlParams(
      gradientParams: const GradientParams(
        multX: 2.0,
        multY: 2.0,
        brightness: 1.0,
      ),
      effectParams: const EffectParams(
        mouseInfluence: -0.2,
        scale: 1.25,
        noise: 1.5,
        bw: 0.0,
      ),
      color: primary,
      color2: secondary,
      shadowColor: shadow,
      backgroundColor: bg,
      isDark: true,
      scrimFrom: 170 / 255,
      scrimTo: 1.0,
      scrimRadius: 1.5,
    );

    expect(params.colorR, closeTo(primary.r, 1e-6));
    expect(params.colorG, closeTo(primary.g, 1e-6));
    expect(params.colorB, closeTo(primary.b, 1e-6));
    expect(params.color2R, closeTo(secondary.r, 1e-6));
    expect(params.hueDeg, 180.0);
    expect(params.brightness, 1.0);
    expect(params.mouseInfluence, -0.2);
    expect(params.scale, 1.25);
    expect(params.noise, 1.5);
    expect(params.scrimFrom, closeTo(170 / 255, 1e-6));
    expect(params.scrimTo, 1.0);
    expect(params.scrimRadius, 1.5);
    expect(params.isDark, isTrue);
  });

  test('computeCoverWallMosaicSize preserves aspect ratio and caps at 2048', () {
    final phone = computeCoverWallMosaicSize(
      logicalWidth: 360,
      logicalHeight: 808,
      devicePixelRatio: 3.0,
    );
    expect(phone.width, 912);
    expect(phone.height, 2048);
    expect(phone.scale, closeTo(phone.width / 360, 1e-6));

    final small = computeCoverWallMosaicSize(
      logicalWidth: 400,
      logicalHeight: 300,
      devicePixelRatio: 2.0,
    );
    expect(small.width, 800);
    expect(small.height, 600);
    expect(small.scale, closeTo(2.0, 1e-6));
  });

  testWidgets(
    'UnifiedCoverWallGlSurface shares one EGL context and offsets LyricsDisplay without a second Texture',
    (tester) async {
      final semanticsHandle = tester.ensureSemantics();
      try {
        final fakeController = _FakeGlController();
        var factoryCalls = 0;
        final interpolated = ValueNotifier<double>(500.0);
        addTearDown(interpolated.dispose);

        final lyrics = [
          LyricContentLine(
            startTime: 0,
            endTime: 3000,
            sections: [
              LyricContentLineSection(
                startTime: 0,
                endTime: 3000,
                content: 'Unified line',
              ),
            ],
          ),
        ];

        await tester.pumpWidget(
          FluentApp(
            home: ChangeNotifierProvider<ResponsiveProvider>.value(
              value: _Desktop(),
              child: SizedBox(
                width: 800,
                height: 600,
                child: UnifiedCoverWallGlSurface(
                  gradientParams: const GradientParams(
                    multX: 2.0,
                    multY: 2.0,
                    brightness: 1.0,
                  ),
                  effectParams: const EffectParams(
                    mouseInfluence: -0.2,
                    scale: 1.25,
                    noise: 1.5,
                    bw: 0.0,
                  ),
                  color: Colors.blue,
                  color2: Colors.black,
                  shadowColor: Colors.black,
                  backgroundColor: Colors.black,
                  isDark: true,
                  scrimFrom: 170 / 255,
                  enableLyricsOverlay: true,
                  enableNativeGl: true,
                  glControllerFactory: () {
                    factoryCalls++;
                    return fakeController;
                  },
                  loadPaths: () async => const [],
                  builder: (context, handle) {
                    if (handle == null) {
                      return const Text('fallback-active');
                    }
                    return Stack(
                      children: [
                        Positioned(
                          left: 200,
                          top: 60,
                          width: 600,
                          height: 540,
                          child: LyricsDisplay(
                            lyrics: lyrics,
                            currentTimeMilliseconds: 500,
                            activeLines: const [0],
                            interpolatedTime: interpolated,
                            enableNativeGl: true,
                            glControllerFactory: () {
                              factoryCalls++;
                              return _FakeGlController();
                            },
                          ),
                        ),
                      ],
                    );
                  },
                ),
              ),
            ),
          ),
        );

        await tester.pump();
        await tester.pump(const Duration(milliseconds: 50));

        final marksAfterInit = fakeController.markFrameCalls;
        for (var i = 0; i < 6; i++) {
          await tester.pump(const Duration(milliseconds: 40));
        }

        expect(factoryCalls, 1);
        expect(fakeController.lastScene, kUnifiedCoverWallGlSceneId);
        expect(fakeController.lastOverlayEnabled, isTrue);
        expect(fakeController.clearCoverWallTexCalls, 1);
        expect(fakeController.resizeCalls, 0);
        expect(fakeController.markFrameCalls, marksAfterInit);
        expect(marksAfterInit, 0);
        expect(find.byType(Texture), findsOneWidget);
        expect(find.byType(NativeLyricsSurface), findsOneWidget);
        expect(find.text('fallback-active'), findsNothing);

        final lineSemantics = find.bySemanticsLabel('Unified line');
        expect(lineSemantics, findsOneWidget);
        expect(
          tester.getSemantics(lineSemantics).flagsCollection.isSelected,
          Tristate.isTrue,
        );
      } finally {
        UnifiedCoverWallGlSurface.debugResetSharedLease();
        semanticsHandle.dispose();
      }
    },
  );

  testWidgets(
    'UnifiedCoverWallGlSurface falls back when create throws MissingPluginException',
    (tester) async {
      await tester.pumpWidget(
        FluentApp(
          home: SizedBox(
            width: 400,
            height: 300,
            child: UnifiedCoverWallGlSurface(
              gradientParams: const GradientParams(
                multX: 2.0,
                multY: 2.0,
                brightness: 1.0,
              ),
              effectParams: const EffectParams(
                mouseInfluence: -0.2,
                scale: 1.25,
                noise: 1.5,
                bw: 0.0,
              ),
              color: Colors.blue,
              color2: Colors.black,
              shadowColor: Colors.black,
              backgroundColor: Colors.black,
              isDark: true,
              scrimFrom: 20 / 255,
              enableNativeGl: true,
              glControllerFactory: () => _FakeGlController(
                throwOnCreate: MissingPluginException('missing'),
              ),
              loadPaths: () async => const [],
              builder: (context, handle) => Text(
                handle == null ? 'flutter-fallback' : 'gl-active',
              ),
            ),
          ),
        ),
      );

      await tester.pump();
      await tester.pump(const Duration(milliseconds: 50));

      expect(find.byType(Texture), findsNothing);
      expect(find.text('flutter-fallback'), findsOneWidget);
    },
  );

  testWidgets(
    'LyricsDisplay waits for initializing UnifiedCoverWallGlScope without spawning a second controller',
    (tester) async {
      final createGate = Completer<int>();
      final sharedController = _FakeGlController(createGate: createGate);
      var parentFactoryCalls = 0;
      var childFactoryCalls = 0;
      final interpolated = ValueNotifier<double>(500.0);
      addTearDown(interpolated.dispose);

      final lyrics = [
        LyricContentLine(
          startTime: 0,
          endTime: 3000,
          sections: [
            LyricContentLineSection(
              startTime: 0,
              endTime: 3000,
              content: 'Waiting line',
            ),
          ],
        ),
      ];

      await tester.pumpWidget(
        FluentApp(
          home: ChangeNotifierProvider<ResponsiveProvider>.value(
            value: _Desktop(),
            child: SizedBox(
              width: 800,
              height: 600,
              child: UnifiedCoverWallGlSurface(
                gradientParams: const GradientParams(
                  multX: 2.0,
                  multY: 2.0,
                  brightness: 1.0,
                ),
                effectParams: const EffectParams(
                  mouseInfluence: -0.2,
                  scale: 1.25,
                  noise: 1.5,
                  bw: 0.0,
                ),
                color: Colors.blue,
                color2: Colors.black,
                shadowColor: Colors.black,
                backgroundColor: Colors.black,
                isDark: true,
                scrimFrom: 170 / 255,
                enableLyricsOverlay: true,
                enableNativeGl: true,
                glControllerFactory: () {
                  parentFactoryCalls++;
                  return sharedController;
                },
                loadPaths: () async => const [],
                builder: (context, handle) => LyricsDisplay(
                  lyrics: lyrics,
                  currentTimeMilliseconds: 500,
                  activeLines: const [0],
                  interpolatedTime: interpolated,
                  enableNativeGl: true,
                  glControllerFactory: () {
                    childFactoryCalls++;
                    return _FakeGlController();
                  },
                ),
              ),
            ),
          ),
        ),
      );

      // Flush post-frame init while create() is still pending.
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 50));

      expect(parentFactoryCalls, 1);
      expect(childFactoryCalls, 0);
      expect(find.byType(LyricLine), findsNothing);
      expect(find.byType(NativeLyricsSurface), findsNothing);

      // Complete shared controller initialization.
      createGate.complete(99);
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 50));

      expect(parentFactoryCalls, 1);
      expect(childFactoryCalls, 0);
      expect(find.byType(Texture), findsOneWidget);
      expect(find.byType(NativeLyricsSurface), findsOneWidget);
      UnifiedCoverWallGlSurface.debugResetSharedLease();
    },
  );

  testWidgets(
    'NativeLyricsSurface caches external backdrop offset across word-timed ticks',
    (tester) async {
      final fakeController = _FakeGlController();
      await fakeController.create(
        width: 800,
        height: 600,
        shaderDir: '',
        assetDir: '',
        sceneId: kUnifiedCoverWallGlSceneId,
      );
      addTearDown(fakeController.dispose);

      final backdropKey = GlobalKey();
      final interpolated = ValueNotifier<double>(500.0);
      addTearDown(interpolated.dispose);
      final lyrics = [
        LyricContentLine(
          startTime: 0,
          endTime: 3000,
          sections: [
            LyricContentLineSection(
              startTime: 0,
              endTime: 1500,
              content: 'Alpha ',
            ),
            LyricContentLineSection(
              startTime: 1500,
              endTime: 3000,
              content: 'Beta',
            ),
          ],
        ),
      ];

      Widget buildTree(double width) {
        return FluentApp(
          home: ChangeNotifierProvider<ResponsiveProvider>.value(
            value: _Desktop(),
            child: SizedBox(
              width: width,
              height: 600,
              child: Stack(
                children: [
                  Positioned.fill(
                    child: SizedBox.expand(key: backdropKey),
                  ),
                  Positioned(
                    left: 200,
                    top: 60,
                    width: width - 200,
                    height: 540,
                    child: LyricsDisplay(
                      lyrics: lyrics,
                      currentTimeMilliseconds: 500,
                      activeLines: const [0],
                      interpolatedTime: interpolated,
                      enableNativeGl: true,
                      externalGlHandle: UnifiedCoverWallGlHandle(
                        controller: fakeController,
                        textureId: 42,
                        backdropKey: backdropKey,
                      ),
                    ),
                  ),
                ],
              ),
            ),
          ),
        );
      }

      await tester.pumpWidget(buildTree(800));
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 20));

      final dynamic surfaceState = tester.state(
        find.byType(NativeLyricsSurface),
      );
      expect(surfaceState.debugExternalOffsetLookups, 1);

      // Multiple interpolatedTime updates must reuse the cached offset.
      for (var i = 1; i <= 5; i++) {
        interpolated.value = 500.0 + i * 50.0;
        await tester.pump(const Duration(milliseconds: 16));
      }
      expect(surfaceState.debugExternalOffsetLookups, 1);

      // Resizing the viewport invalidates and recomputes the cached offset.
      await tester.pumpWidget(buildTree(900));
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 20));
      expect(surfaceState.debugExternalOffsetLookups, 2);
    },
  );

  testWidgets(
    'UnifiedCoverWallGlSurface reuses shared controller on route replacement and disposes after grace window',
    (tester) async {
      final sharedController = _FakeGlController();
      var factoryCalls = 0;

      Widget buildSurface({
        required Key key,
        required bool enableLyricsOverlay,
      }) {
        return FluentApp(
          home: SizedBox(
            width: 800,
            height: 600,
            child: UnifiedCoverWallGlSurface(
              key: key,
              gradientParams: const GradientParams(
                multX: 2.0,
                multY: 2.0,
                brightness: 1.0,
              ),
              effectParams: const EffectParams(
                mouseInfluence: -0.2,
                scale: 1.25,
                noise: 1.5,
                bw: 0.0,
              ),
              color: Colors.blue,
              color2: Colors.black,
              shadowColor: Colors.black,
              backgroundColor: Colors.black,
              isDark: true,
              scrimFrom: 170 / 255,
              enableLyricsOverlay: enableLyricsOverlay,
              enableNativeGl: true,
              glControllerFactory: () {
                factoryCalls++;
                return sharedController;
              },
              loadPaths: () async => const [],
              builder: (context, handle) => Text(
                handle == null ? 'fallback' : 'tex-${handle.textureId}',
              ),
            ),
          ),
        );
      }

      // Mount /cover_wall route (overlay disabled).
      await tester.pumpWidget(
        buildSurface(key: const ValueKey('cover_wall'), enableLyricsOverlay: false),
      );
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 50));

      expect(factoryCalls, 1);
      expect(sharedController.createCalls, 1);
      expect(sharedController.disposeCalls, 0);
      expect(sharedController.lastOverlayEnabled, isFalse);
      expect(sharedController.clearCoverWallTexCalls, 1);
      expect(find.text('tex-42'), findsOneWidget);

      // Simulate $replace('/lyrics'): distinct widget key, overlay enabled.
      await tester.pumpWidget(
        buildSurface(key: const ValueKey('lyrics'), enableLyricsOverlay: true),
      );
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 50));

      expect(factoryCalls, 1);
      expect(sharedController.createCalls, 1);
      expect(sharedController.disposeCalls, 0);
      expect(sharedController.isDisposed, isFalse);
      expect(sharedController.lastOverlayEnabled, isTrue);
      expect(sharedController.setOverlayCalls, 2);
      // Duplicate mosaic clear/upload is skipped on handoff.
      expect(sharedController.clearCoverWallTexCalls, 1);
      expect(sharedController.lastPaused, isFalse);
      expect(find.text('tex-42'), findsOneWidget);

      // Navigating away to /library retains the lease during the grace window.
      await tester.pumpWidget(const FluentApp(home: SizedBox.shrink()));
      await tester.pump(const Duration(milliseconds: 200));
      expect(sharedController.disposeCalls, 0);
      expect(sharedController.isDisposed, isFalse);

      // After the grace window elapses, the controller is cleanly disposed.
      await tester.pump(const Duration(milliseconds: 400));
      expect(sharedController.disposeCalls, 1);
      expect(sharedController.isDisposed, isTrue);
    },
  );
}
