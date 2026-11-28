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
    expect(find.text('GPU Score'), findsOneWidget);
    expect(find.text('1683 FPS'), findsOneWidget);
    expect(find.text('GPU Tier'), findsOneWidget);
    expect(find.text('Tier 3'), findsOneWidget);
  });
}
