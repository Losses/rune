import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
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
}
