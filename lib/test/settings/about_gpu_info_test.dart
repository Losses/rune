import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:rune/bindings/bindings.dart';
import 'package:rune/l10n/app_localizations.dart';
import 'package:rune/screens/settings_about/settings_about.dart';
import 'package:rune/utils/gpu_info.dart';

const _channel = MethodChannel(GpuInfo.channelName);

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  final messenger =
      TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;

  tearDown(() {
    messenger.setMockMethodCallHandler(_channel, null);
    GpuInfo.resetCacheForTesting();
  });

  test('returns trimmed GPU name from platform channel', () async {
    messenger.setMockMethodCallHandler(_channel, (call) async {
      expect(call.method, 'getRendererGpu');
      return '  Apple M2  ';
    });

    expect(await GpuInfo.getRendererGpu(), 'Apple M2');
  });

  test('returns null for empty, missing plugin, or platform error', () async {
    messenger.setMockMethodCallHandler(_channel, (call) async => '   ');
    expect(await GpuInfo.getRendererGpu(), isNull);

    messenger.setMockMethodCallHandler(_channel, null);
    expect(await GpuInfo.getRendererGpu(), isNull);

    messenger.setMockMethodCallHandler(_channel, (call) async {
      throw PlatformException(code: 'unavailable');
    });
    expect(await GpuInfo.getRendererGpu(), isNull);
  });

  test('getPerformance lazily loads once and caches score and tier', () async {
    var rendererCalls = 0;
    var lookupCalls = 0;

    Future<String?> fakeRenderer() async {
      rendererCalls += 1;
      return 'AMD Radeon RX 7900 XTX';
    }

    Future<LookupGpuBenchmarkResponse> fakeLookup(
      String rendererName, {
      bool? isMobileHint,
    }) async {
      lookupCalls += 1;
      return LookupGpuBenchmarkResponse(
        status: GpuMatchStatus.exact,
        matchedKey: 'amd radeon rx 7900 xtx',
        score: lookupCalls == 1 ? 1683 : 1700,
        onscreenFps: 753,
        tier: 3,
        confidencePct: 100,
        isImputed: false,
        quirks: 0,
      );
    }

    expect(GpuInfo.cachedPerformance, isNull);
    expect(GpuInfo.cachedTier, isNull);
    expect(GpuInfo.cachedScore, isNull);
    expect(rendererCalls, 0);
    expect(lookupCalls, 0);

    final first = await GpuInfo.getPerformance(
      rendererProvider: fakeRenderer,
      benchmarkLookup: fakeLookup,
      isMobileHint: false,
    );
    expect(first, isNotNull);
    expect(first!.score, 1683);
    expect(first.tier, 3);
    expect(rendererCalls, 1);
    expect(lookupCalls, 1);
    expect(GpuInfo.cachedTier, 3);
    expect(GpuInfo.cachedScore, 1683);

    final second = await GpuInfo.getPerformance(
      rendererProvider: fakeRenderer,
      benchmarkLookup: fakeLookup,
      isMobileHint: false,
    );
    expect(second, same(first));
    expect(rendererCalls, 1);
    expect(lookupCalls, 1);

    final refreshed = await GpuInfo.getPerformance(
      forceRefresh: true,
      rendererProvider: fakeRenderer,
      benchmarkLookup: fakeLookup,
      isMobileHint: false,
    );
    expect(refreshed, isNotNull);
    expect(refreshed!.score, 1700);
    expect(GpuInfo.cachedScore, 1700);
    expect(rendererCalls, 2);
    expect(lookupCalls, 2);

    GpuInfo.resetCacheForTesting();
    expect(GpuInfo.cachedPerformance, isNull);
    expect(GpuInfo.cachedTier, isNull);
    expect(GpuInfo.cachedScore, isNull);
  });

  test('getRendererGpuInfo parses PCI IDs and falls back to getRendererGpu',
      () async {
    messenger.setMockMethodCallHandler(_channel, (call) async {
      expect(call.method, 'getRendererGpuInfo');
      return <String, Object?>{
        'name': '  Intel(R) UHD Graphics 600 ',
        'vendorId': 0x8086,
        'deviceId': 0x3185,
        'revision': 0x03,
      };
    });

    final info = await GpuInfo.getRendererGpuInfo();
    expect(info, isNotNull);
    expect(info!.name, 'Intel(R) UHD Graphics 600');
    expect(info.vendorId, 0x8086);
    expect(info.deviceId, 0x3185);
    expect(info.revision, 0x03);

    // Fallback when native runner only implements legacy getRendererGpu (e.g. macOS/Android).
    messenger.setMockMethodCallHandler(_channel, (call) async {
      if (call.method == 'getRendererGpuInfo') {
        throw MissingPluginException('not implemented');
      }
      expect(call.method, 'getRendererGpu');
      return 'Apple M3 Max';
    });

    final fallback = await GpuInfo.getRendererGpuInfo();
    expect(fallback, isNotNull);
    expect(fallback!.name, 'Apple M3 Max');
    expect(fallback.vendorId, isNull);
    expect(fallback.deviceId, isNull);
    expect(fallback.revision, isNull);
  });

  test('getPerformance passes PCI IDs and propagates quirks bitmask', () async {
    int? seenVendor;
    int? seenDevice;
    int? seenRevision;

    final perf = await GpuInfo.getPerformance(
      rendererInfoProvider: () async => const RendererGpuInfo(
        name: 'Intel(R) UHD Graphics 600',
        vendorId: 0x8086,
        deviceId: 0x3185,
        revision: 0x03,
      ),
      benchmarkLookupWithHint: (
        rendererName, {
        bool? isMobileHint,
        int? vendorId,
        int? deviceId,
        int? revisionId,
      }) async {
        seenVendor = vendorId;
        seenDevice = deviceId;
        seenRevision = revisionId;
        return const LookupGpuBenchmarkResponse(
          status: GpuMatchStatus.pciExact,
          matchedKey: 'intel uhd 600',
          score: 19,
          onscreenFps: 17,
          tier: 1,
          confidencePct: 100,
          isImputed: false,
          quirks: 1,
        );
      },
      isMobileHint: false,
    );

    expect(seenVendor, 0x8086);
    expect(seenDevice, 0x3185);
    expect(seenRevision, 0x03);
    expect(perf, isNotNull);
    expect(perf!.status, GpuMatchStatus.pciExact);
    expect(perf.quirks, 1);
    expect(GpuInfo.cachedQuirks, 1);
  });

  testWidgets('SystemInfo renders the GPU row', (tester) async {
    await tester.pumpWidget(
      const FluentApp(
        localizationsDelegates: AppLocalizations.localizationsDelegates,
        supportedLocales: AppLocalizations.supportedLocales,
        locale: Locale('en'),
        home: SystemInfo(
          data: null,
          gpuName: 'AMD Radeon RX 7900 XTX',
        ),
      ),
    );
    await tester.pumpAndSettle();

    expect(find.text('GPU'), findsOneWidget);
    expect(find.text('AMD Radeon RX 7900 XTX'), findsOneWidget);
  });

  testWidgets('SystemInfo renders GPU Score and GPU Tier when available',
      (tester) async {
    await tester.pumpWidget(
      const FluentApp(
        localizationsDelegates: AppLocalizations.localizationsDelegates,
        supportedLocales: AppLocalizations.supportedLocales,
        locale: Locale('en'),
        home: SystemInfo(
          data: null,
          gpuPerformance: GpuPerformanceInfo(
            rendererName: 'AMD Radeon RX 7900 XTX',
            matchedKey: 'amd radeon rx 7900 xtx',
            status: GpuMatchStatus.exact,
            score: 1683,
            onscreenFps: 753,
            tier: 3,
            confidencePct: 100,
            isImputed: false,
          ),
        ),
      ),
    );
    await tester.pumpAndSettle();

    expect(find.text('GPU'), findsOneWidget);
    expect(find.text('AMD Radeon RX 7900 XTX'), findsOneWidget);
    expect(find.text('GPU score'), findsOneWidget);
    expect(find.text('1683 FPS'), findsOneWidget);
    expect(find.text('GPU tier'), findsOneWidget);
    expect(find.text('Tier 3'), findsOneWidget);
  });
}
