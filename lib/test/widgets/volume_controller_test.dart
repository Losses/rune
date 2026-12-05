import 'dart:async';

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';

import '../../bindings/bindings.dart';
import '../../providers/volume.dart';
import '../../utils/system_volume.dart';
import '../../widgets/playback_controller/constants/controller_items.dart';
import '../../widgets/playback_controller/volume_button.dart';

class _System implements SystemVolume {
  @override
  Future<SystemVolumeState?> read() async =>
      const SystemVolumeState(volume: 0.5, settable: true);

  @override
  Future<bool> set(double volume) async => true;

  @override
  Stream<SystemVolumeState> get changes => const Stream.empty();
}

Future<VolumeProvider> _pump(
  WidgetTester tester, {
  required bool hosted,
  required TargetPlatform platform,
}) async {
  final provider = VolumeProvider(
    readStoredVolume: () async => null,
    writeStoredVolume: (_) async {},
    sendVolumeRequest: (_) {},
    systemVolume: _System(),
    hosted: HostedSignal(latest: hosted, changes: const Stream.empty()),
    platform: platform,
  );
  addTearDown(provider.dispose);
  await tester.pumpWidget(
    ChangeNotifierProvider.value(
      value: provider,
      child: const FluentApp(
        home: ScaffoldPage(
          content: VolumeController(width: 200, height: 40, vertical: false),
        ),
      ),
    ),
  );
  await tester.pump();
  return provider;
}

void main() {
  testWidgets(
    'the system volume view replaces the slider on iOS while hosted',
    (tester) async {
      debugDefaultTargetPlatformOverride = TargetPlatform.iOS;
      await _pump(tester, hosted: true, platform: TargetPlatform.iOS);
      expect(find.byType(UiKitView), findsOneWidget);
      expect(find.byType(Slider), findsNothing);
      // Before the test ends, which checks that no debug override is left.
      debugDefaultTargetPlatformOverride = null;
    },
  );

  testWidgets('the slider stays on iOS for Rune\'s own volume', (tester) async {
    debugDefaultTargetPlatformOverride = TargetPlatform.iOS;
    await _pump(tester, hosted: false, platform: TargetPlatform.iOS);
    expect(find.byType(UiKitView), findsNothing);
    expect(find.byType(Slider), findsOneWidget);
    debugDefaultTargetPlatformOverride = null;
  });

  testWidgets('the slider stays on macOS while hosted, and drives the system', (
    tester,
  ) async {
    debugDefaultTargetPlatformOverride = TargetPlatform.macOS;
    final provider = await _pump(
      tester,
      hosted: true,
      platform: TargetPlatform.macOS,
    );
    expect(find.byType(UiKitView), findsNothing);
    expect(find.byType(Slider), findsOneWidget);
    expect(provider.usesSystemVolume, isTrue);
    debugDefaultTargetPlatformOverride = null;
  });

  testWidgets(
    'the slider stays on Android while hosted, and drives the system',
    (tester) async {
      debugDefaultTargetPlatformOverride = TargetPlatform.android;
      final provider = await _pump(
        tester,
        hosted: true,
        platform: TargetPlatform.android,
      );
      expect(find.byType(UiKitView), findsNothing);
      expect(find.byType(Slider), findsOneWidget);
      expect(provider.usesSystemVolume, isTrue);
      expect(provider.adjustable, isTrue);
      debugDefaultTargetPlatformOverride = null;
    },
  );

  testWidgets(
    'passes Fluent accent color and brightness to UiKitView and updates in place on theme switch',
    variant: TargetPlatformVariant.only(TargetPlatform.iOS),
    (tester) async {
      final provider = VolumeProvider(
        readStoredVolume: () async => null,
        writeStoredVolume: (_) async {},
        sendVolumeRequest: (_) {},
        systemVolume: _System(),
        hosted: const HostedSignal(latest: true, changes: Stream.empty()),
        platform: TargetPlatform.iOS,
      );
      addTearDown(provider.dispose);

      Widget buildApp(FluentThemeData theme) => ChangeNotifierProvider.value(
        value: provider,
        child: FluentApp(
          theme: theme,
          home: const ScaffoldPage(
            content: VolumeController(width: 200, height: 40, vertical: false),
          ),
        ),
      );

      final lightTheme = FluentThemeData(
        brightness: Brightness.light,
        accentColor: Colors.blue,
      );
      await tester.pumpWidget(buildApp(lightTheme));
      await tester.pump();

      final lightElement = tester.element(find.byType(UiKitView));
      final lightView = tester.widget<UiKitView>(find.byType(UiKitView));
      expect(lightView.viewType, SystemVolume.viewType);
      expect(lightView.creationParamsCodec, isA<StandardMessageCodec>());
      expect(lightView.creationParams, {
        'accentColor': Colors.blue.defaultBrushFor(Brightness.light).toARGB32(),
        'isDark': false,
      });

      final styleUpdates = <Map<Object?, Object?>>[];
      const viewChannel = MethodChannel('${SystemVolume.viewType}/7');
      TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
          .setMockMethodCallHandler(viewChannel, (call) async {
            if (call.method == 'updateStyle') {
              styleUpdates.add(call.arguments as Map<Object?, Object?>);
            }
            return null;
          });
      addTearDown(
        () => TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
            .setMockMethodCallHandler(viewChannel, null),
      );
      lightView.onPlatformViewCreated?.call(7);

      final darkTheme = FluentThemeData(
        brightness: Brightness.dark,
        accentColor: Colors.orange,
      );
      await tester.pumpWidget(buildApp(darkTheme));
      await tester.pumpAndSettle();

      // The native platform view stays mounted in place instead of recreating.
      expect(tester.element(find.byType(UiKitView)), same(lightElement));
      expect(styleUpdates, isNotEmpty);
      expect(styleUpdates.last, {
        'accentColor': Colors.orange
            .defaultBrushFor(Brightness.dark)
            .toARGB32(),
        'isDark': true,
      });
    },
  );

  testWidgets(
    'volume flyout entry uses spacious sizing for the iOS system volume view',
    variant: TargetPlatformVariant.only(TargetPlatform.iOS),
    (tester) async {
      final provider = VolumeProvider(
        readStoredVolume: () async => null,
        writeStoredVolume: (_) async {},
        sendVolumeRequest: (_) {},
        systemVolume: _System(),
        hosted: const HostedSignal(latest: true, changes: Stream.empty()),
        platform: TargetPlatform.iOS,
      );
      addTearDown(provider.dispose);

      await tester.pumpWidget(
        ChangeNotifierProvider.value(
          value: provider,
          child: const FluentApp(home: SizedBox.shrink()),
        ),
      );
      await tester.pump();

      final entry = controllerItems.firstWhere((item) => item.id == 'volume');
      final item = await entry.flyoutEntryBuilder(
        tester.element(find.byType(SizedBox)),
      );

      await tester.pumpWidget(
        ChangeNotifierProvider.value(
          value: provider,
          child: FluentApp(home: ScaffoldPage(content: item.text)),
        ),
      );
      await tester.pump();

      final controller = tester.widget<VolumeController>(
        find.byType(VolumeController),
      );
      expect(controller.width, 148);
      expect(controller.height, 36);
      expect(controller.vertical, isFalse);
      expect(find.byType(UiKitView), findsOneWidget);
    },
  );

  testWidgets(
    'showsSystemVolumeView flips back to false on PlayerHostChanged(hosted: false)',
    variant: TargetPlatformVariant.only(TargetPlatform.iOS),
    (tester) async {
      final hosts = StreamController<PlayerHostChanged>();
      addTearDown(hosts.close);
      final provider = VolumeProvider(
        readStoredVolume: () async => null,
        writeStoredVolume: (_) async {},
        sendVolumeRequest: (_) {},
        systemVolume: _System(),
        hosted: HostedSignal.fromReports(
          latest: const PlayerHostChanged(hosted: true, ownVolume: false),
          changes: hosts.stream,
        ),
        platform: TargetPlatform.iOS,
      );
      addTearDown(provider.dispose);

      await tester.pumpWidget(
        ChangeNotifierProvider.value(
          value: provider,
          child: const FluentApp(
            home: ScaffoldPage(
              content: VolumeController(width: 200, height: 40, vertical: false),
            ),
          ),
        ),
      );
      await tester.pump();

      expect(provider.showsSystemVolumeView, isTrue);
      expect(find.byType(UiKitView), findsOneWidget);
      expect(find.byType(Slider), findsNothing);

      hosts.add(const PlayerHostChanged(hosted: false, ownVolume: false));
      await tester.pump();
      await tester.pump();

      expect(provider.showsSystemVolumeView, isFalse);
      expect(find.byType(UiKitView), findsNothing);
      expect(find.byType(Slider), findsOneWidget);
    },
  );
}
