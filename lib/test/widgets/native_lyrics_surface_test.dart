import 'dart:typed_data';
import 'dart:ui' show Tristate;

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:rune_gl_texture/rune_gl_texture.dart';

import '../../bindings/bindings.dart';
import '../../providers/request_capabilities.dart';
import '../../providers/responsive_providers.dart';
import '../../screens/lyrics/widgets/lyric_display.dart';
import '../../screens/lyrics/widgets/lyric_line.dart';
import '../../screens/lyrics/widgets/native_lyrics_surface.dart';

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
  _FakeGlController({this.throwOnCreate});

  final Object? throwOnCreate;
  int? _fakeTextureId;
  bool _fakeDisposed = false;
  String? lastScene;
  final List<int> uploadedLineIds = [];
  final List<Uint8List> sentFrames = [];
  int clearCalls = 0;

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
    if (throwOnCreate != null) {
      throw throwOnCreate!;
    }
    _fakeTextureId = 42;
    lastScene = sceneId;
    return 42;
  }

  @override
  Future<void> resize(int width, int height) async {}

  @override
  Future<void> setScene(String sceneId) async {
    lastScene = sceneId;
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
    _fakeDisposed = true;
    _fakeTextureId = null;
  }
}

void main() {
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
}
