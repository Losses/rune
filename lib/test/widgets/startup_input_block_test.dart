import 'dart:async';

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';

import '../../bindings/bindings.dart';
import '../../constants/configurations.dart';
import '../../l10n/app_localizations.dart';
import '../../l10n/app_localizations_en.dart';
import '../../main.dart';
import '../../providers/crash.dart';
import '../../providers/library_manager.dart';
import '../../providers/library_open_state.dart';
import '../../providers/library_registry.dart';
import '../../providers/linux_custom_window_controls.dart';
import '../../providers/responsive_providers.dart';
import '../../providers/router_path.dart';
import '../../providers/status.dart';
import '../../providers/visualizer_lab.dart';
import '../../providers/visualizer_scenes.dart';
import '../../screens/home/widgets/select_library.dart';
import '../../utils/device_sign_in.dart';
import '../../utils/settings_manager.dart';
import '../../widgets/ax_reveal/widgets/reveal_effect_context.dart';
import '../../widgets/banding_animation/branding_animation.dart';
import '../../widgets/router/scale_fade_container.dart';
import '../../widgets/router/rune_router_frame_implementation.dart';
import '../../widgets/settings/settings_button.dart';

void main() {
  setUpAll(() async {
    SettingsManager.useInMemoryForTesting();
    await SettingsManager().setValue<String>(kBandingSfxKey, 'mute');
    cafeMode = false;
    disableBrandingAnimation = true;
  });

  group('router frame during the branding animation', () {
    testWidgets('does not deliver taps to the content until it is revealed', (
      tester,
    ) async {
      final taps = await _pumpFrame(tester, brandingDisabled: false);

      // During the opening phase (0-3200ms) the heavy main content is not yet
      // mounted, so taps on its region cannot reach it.
      expect(find.text(_contentLabel), findsNothing);
      await tester.tapAt(const Offset(50, 50));
      expect(taps(), 0);

      // At 3300ms the main content mounts hidden behind ScaleFadeContainer,
      // still ignoring pointer events until the reveal handoff (3850ms).
      await tester.pump(const Duration(milliseconds: 3300));
      expect(find.text(_contentLabel), findsOneWidget);
      await tester.tap(find.text(_contentLabel), warnIfMissed: false);
      expect(taps(), 0);

      await tester.pump(const Duration(milliseconds: 1100));

      await tester.tap(find.text(_contentLabel));
      expect(taps(), 1);

      await _unmount(tester);
    });

    testWidgets(
      'keeps ScaleFadeContainer and content mounted when branding completes',
      (tester) async {
        var initCount = 0;
        var disposeCount = 0;
        await _pumpFrame(
          tester,
          brandingDisabled: false,
          content: _LifecycleProbe(
            onInit: () => initCount++,
            onDispose: () => disposeCount++,
            child: const Text(_contentLabel),
          ),
        );

        // Mount phase (3200ms): content mounts once, hidden behind branding.
        await tester.pump(const Duration(milliseconds: 3300));
        expect(find.byType(BrandingAnimation), findsOneWidget);
        expect(find.byType(ScaleFadeContainer), findsOneWidget);
        expect(initCount, 1);
        expect(disposeCount, 0);

        final scaleFadeStateBefore = tester.state<ScaleFadeContainerState>(
          find.byType(ScaleFadeContainer),
        );

        // Advance past reveal handoff (3850ms) and branding removal (4000ms).
        await tester.pump(const Duration(milliseconds: 600));
        await tester.pump(const Duration(milliseconds: 200));

        expect(find.byType(BrandingAnimation), findsNothing);
        expect(find.byType(ScaleFadeContainer), findsOneWidget);
        final scaleFadeStateAfter = tester.state<ScaleFadeContainerState>(
          find.byType(ScaleFadeContainer),
        );
        expect(identical(scaleFadeStateAfter, scaleFadeStateBefore), isTrue);
        expect(initCount, 1);
        expect(disposeCount, 0);

        await _unmount(tester);
      },
    );

    testWidgets('delivers taps immediately when the animation is disabled', (
      tester,
    ) async {
      final taps = await _pumpFrame(tester, brandingDisabled: true);

      await tester.tap(find.text(_contentLabel));
      expect(taps(), 1);

      await _unmount(tester);
    });

    testWidgets('lets content that autofocuses have focus once revealed', (
      tester,
    ) async {
      final focusNode = FocusNode();
      addTearDown(focusNode.dispose);
      await _pumpFrame(
        tester,
        brandingDisabled: false,
        content: Navigator(
          onGenerateRoute: (settings) => PageRouteBuilder<void>(
            settings: settings,
            pageBuilder: (context, _, _) => Focus(
              autofocus: true,
              focusNode: focusNode,
              child: const Text(_contentLabel),
            ),
          ),
        ),
      );

      await tester.pump(_revealDelay);

      expect(focusNode.hasPrimaryFocus, isTrue);

      await _unmount(tester);
    });
  });

  group('branding animation', () {
    testWidgets('completes when the startup sound cannot be loaded', (
      tester,
    ) async {
      Future<void> chooseSfx(String sfx) async {
        await tester.runAsync(
          () => SettingsManager().setValue<String>(kBandingSfxKey, sfx),
        );
      }

      await chooseSfx('tech');
      addTearDown(
        () => SettingsManager().setValue<String>(kBandingSfxKey, 'mute'),
      );
      var completed = 0;
      await tester.pumpWidget(
        FluentApp(home: BrandingAnimation(onCompleted: () => completed++)),
      );

      // The sound is read and loaded with real asynchronous work, which fails
      // under the test binding; the animation must start regardless.
      for (var i = 0; i < 100 && completed == 0; i++) {
        await tester.runAsync(
          () => Future<void>.delayed(const Duration(milliseconds: 10)),
        );
        await tester.pump(const Duration(seconds: 1));
      }

      expect(completed, 1);
      await _unmount(tester);
    });
  });

  group('scale fade container', () {
    testWidgets('delivers taps on the first frame without a delay', (
      tester,
    ) async {
      var taps = 0;
      await tester.pumpWidget(_scaleFade(Duration.zero, () => taps++));

      await tester.tap(find.text(_contentLabel));
      expect(taps, 1);

      await _unmount(tester);
    });

    testWidgets('blocks taps until the delay has passed', (tester) async {
      var taps = 0;
      const delay = Duration(seconds: 2);
      await tester.pumpWidget(_scaleFade(delay, () => taps++));

      await tester.tap(find.text(_contentLabel), warnIfMissed: false);
      expect(taps, 0);

      await tester.pump(delay);
      await tester.tap(find.text(_contentLabel));
      expect(taps, 1);

      await _unmount(tester);
    });
  });

  group('select library page', () {
    testWidgets('ignores a second tap while a library is opening', (
      tester,
    ) async {
      final libraries = _Libraries();
      await _pumpSelectLibrary(tester, libraries);

      expect(_tilesEnabled(tester), [true, true]);

      await tester.tap(find.byType(SettingsButton).last);
      await tester.pump();
      expect(_tilesEnabled(tester), [false, false]);
      await tester.tap(find.byType(SettingsButton).last);
      await tester.pump();
      expect(libraries.opened, ['record-1']);

      libraries.finishOpening();
      await tester.pumpAndSettle();
      expect(libraries.opened, ['record-1']);
      expect(find.text(_libraryPageLabel), findsOneWidget);
      await _unmount(tester);
    });

    testWidgets('ignores a second tap made before the page rebuilds', (
      tester,
    ) async {
      final libraries = _Libraries();
      await _pumpSelectLibrary(tester, libraries);

      final tile = find.byType(SettingsButton).last;
      await tester.tap(tile);
      await tester.tap(tile);
      await tester.pump();
      expect(libraries.opened, ['record-1']);

      libraries.finishOpening();
      await tester.pumpAndSettle();
      await _unmount(tester);
    });

    testWidgets('opens again after an open failed', (tester) async {
      final libraries = _Libraries();
      await _pumpSelectLibrary(tester, libraries);

      await tester.tap(find.byType(SettingsButton).last);
      await tester.pump();
      expect(_tilesEnabled(tester), [false, false]);
      libraries.failOpening(StateError('unreachable'));
      await tester.pumpAndSettle();
      expect(libraries.opened, ['record-1']);
      expect(find.byType(ContentDialog), findsOneWidget);
      expect(find.text(_libraryPageLabel), findsNothing);
      await tester.tap(find.text(AppLocalizationsEn().close));
      await tester.pumpAndSettle();
      expect(find.byType(ContentDialog), findsNothing);
      expect(_tilesEnabled(tester), [true, true]);

      await tester.tap(find.byType(SettingsButton).last);
      await tester.pump();
      expect(libraries.opened, ['record-1', 'record-1']);

      libraries.finishOpening();
      await tester.pumpAndSettle();
      expect(find.text(_libraryPageLabel), findsOneWidget);
      await _unmount(tester);
    });
  });
}

const _contentLabel = 'Library content';
const _libraryPageLabel = 'Library page';

/// Whether the "Add library" button and the library tile can be pressed, in
/// that order.
List<bool> _tilesEnabled(WidgetTester tester) => tester
    .widgetList<Button>(
      find.descendant(
        of: find.byType(SettingsButton),
        matching: find.byType(Button),
      ),
    )
    .map((button) => button.onPressed != null)
    .toList();

const _contentTapSize = Size(200, 100);
const _revealDelay = Duration(milliseconds: 4400);

Widget _scaleFade(Duration delay, VoidCallback onTap) => FluentApp(
  home: ScaleFadeContainer(
    delay: delay,
    child: Center(
      child: GestureDetector(
        behavior: HitTestBehavior.opaque,
        onTap: onTap,
        child: SizedBox.fromSize(
          size: _contentTapSize,
          child: const Text(_contentLabel),
        ),
      ),
    ),
  ),
);

Future<void> _unmount(WidgetTester tester) async {
  await tester.pumpWidget(const SizedBox());
  await tester.pump(const Duration(seconds: 2));
}

/// Pumps [RuneRouterFrameImplementation] around a tappable content and returns
/// how many taps the content received.
Future<int Function()> _pumpFrame(
  WidgetTester tester, {
  required bool brandingDisabled,
  Widget? content,
}) async {
  // These exercise the desktop router frame. Widget tests default to Android,
  // where the navigation header keeps no -44 pull-up and would sit over the
  // top-left content, intercepting its taps.
  debugDefaultTargetPlatformOverride = TargetPlatform.windows;
  addTearDown(() => debugDefaultTargetPlatformOverride = null);
  disableBrandingAnimation = brandingDisabled;
  cafeMode = false;
  $router.update('/playlists/detail', null);
  tester.view.devicePixelRatio = 1;
  tester.view.physicalSize = const Size(800, 320);
  addTearDown(tester.view.reset);

  final sizes = ScreenSizeProvider.withWriter(null, (_) async {});
  final responsive = ResponsiveProvider(sizes, () async => null);
  final crash = CrashProvider();
  final library = _OpenLibrary();
  final status = _Status();
  final scenes = _Scenes();
  final lab = _Lab();
  final windowControls = _WindowControls();
  addTearDown(sizes.dispose);
  addTearDown(responsive.dispose);
  addTearDown(crash.dispose);
  addTearDown(library.dispose);
  addTearDown(status.dispose);
  addTearDown(scenes.dispose);
  addTearDown(lab.dispose);
  addTearDown(windowControls.dispose);

  var taps = 0;
  await tester.pumpWidget(
    MultiProvider(
      providers: [
        ChangeNotifierProvider.value(value: sizes),
        ChangeNotifierProvider.value(value: responsive),
        ChangeNotifierProvider.value(value: crash),
        ChangeNotifierProvider.value(value: $router),
        ChangeNotifierProvider<LibraryOpenStateProvider>.value(value: library),
        ChangeNotifierProvider<PlaybackStatusProvider>.value(value: status),
        ChangeNotifierProvider<VisualizerScenesProvider>.value(value: scenes),
        ChangeNotifierProvider<VisualizerLabProvider>.value(value: lab),
        ChangeNotifierProvider<LinuxCustomWindowControlsProvider>.value(
          value: windowControls,
        ),
      ],
      child: FluentApp(
        localizationsDelegates: AppLocalizations.localizationsDelegates,
        supportedLocales: AppLocalizations.supportedLocales,
        home: RevealEffectContext(
          child: RuneRouterFrameImplementation(
            child:
                content ??
                Align(
                  alignment: Alignment.topLeft,
                  child: GestureDetector(
                    behavior: HitTestBehavior.opaque,
                    onTap: () => taps++,
                    child: SizedBox.fromSize(
                      size: _contentTapSize,
                      child: const Text(_contentLabel),
                    ),
                  ),
                ),
          ),
        ),
      ),
    ),
  );
  await tester.pump();
  // The startup-sound lookup awaits the settings init future, which was created
  // in setUpAll's real-async zone; let that cross-zone hop resolve (mute falls
  // back to the local clock) before the timed pumps below, so the timeline is
  // not still waiting for audio when the first large step lands.
  await tester.runAsync(() => Future<void>.delayed(Duration.zero));
  await tester.pump();
  return () => taps;
}

Future<void> _pumpSelectLibrary(
  WidgetTester tester,
  _Libraries libraries,
) async {
  tester.view.devicePixelRatio = 1;
  tester.view.physicalSize = const Size(800, 600);
  addTearDown(tester.view.reset);

  final sizes = ScreenSizeProvider.withWriter(null, (_) async {});
  final responsive = ResponsiveProvider(sizes, () async => null);
  addTearDown(sizes.dispose);
  addTearDown(responsive.dispose);
  final manager = _LibraryManager();
  addTearDown(manager.dispose);
  addTearDown(libraries.dispose);

  await tester.pumpWidget(
    MultiProvider(
      providers: [
        ChangeNotifierProvider.value(value: sizes),
        ChangeNotifierProvider.value(value: responsive),
        ChangeNotifierProvider<LibraryRegistryProvider>.value(value: libraries),
        ChangeNotifierProvider<LibraryManagerProvider>.value(value: manager),
        Provider<DeviceSignIns>(
          create: (context) => DeviceSignIns(libraries, methods: const {}),
        ),
      ],
      child: FluentApp(
        navigatorKey: rootNavigatorKey,
        localizationsDelegates: AppLocalizations.localizationsDelegates,
        supportedLocales: AppLocalizations.supportedLocales,
        onGenerateRoute: (settings) => settings.name == '/library'
            ? FluentPageRoute(
                settings: settings,
                builder: (_) => const Center(child: Text(_libraryPageLabel)),
              )
            : FluentPageRoute(
                settings: settings,
                builder: (_) => const SelectLibraryPage(),
              ),
        initialRoute: '/select',
      ),
    ),
  );
  await tester.pumpAndSettle();
}

/// A registry with one signed-in library whose open stays pending until the
/// test finishes or fails it.
class _Libraries extends ChangeNotifier implements LibraryRegistryProvider {
  final opened = <String>[];
  Completer<OpenLibraryResponse>? _pending;

  @override
  final records = [
    LibraryRecordSummary(
      shareSync: false,
      recordId: 'record-1',
      alias: 'music',
      signedIn: true,
      kind: const LibraryRecordKindSummaryLocal(
        libraryId: 'library-1',
        path: '/music',
      ),
    ),
  ];

  @override
  Future<OpenLibraryResponse> open(String recordId) {
    opened.add(recordId);
    final pending = Completer<OpenLibraryResponse>();
    _pending = pending;
    return pending.future;
  }

  void finishOpening() => _pending!.complete(
    OpenLibraryResponse(
      recordId: 'record-1',
      generation: Uint64.fromBigInt(BigInt.one),
    ),
  );

  void failOpening(Object error) => _pending!.completeError(error);

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

class _LibraryManager extends ChangeNotifier implements LibraryManagerProvider {
  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

class _OpenLibrary extends ChangeNotifier implements LibraryOpenStateProvider {
  @override
  bool get hasOpenLibrary => true;

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

class _Status extends ChangeNotifier implements PlaybackStatusProvider {
  @override
  final playbackStatus = PlaybackStatusState()..state = PlaybackState.paused;

  @override
  bool get notReady => false;

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

class _Scenes extends ChangeNotifier implements VisualizerScenesProvider {
  @override
  bool get sceneShowing => false;

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

class _Lab extends ChangeNotifier implements VisualizerLabProvider {
  @override
  bool get overlayOpen => false;

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

class _WindowControls extends ChangeNotifier
    implements LinuxCustomWindowControlsProvider {
  @override
  bool get enabled => false;

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

class _LifecycleProbe extends StatefulWidget {
  const _LifecycleProbe({
    required this.onInit,
    required this.onDispose,
    required this.child,
  });

  final VoidCallback onInit;
  final VoidCallback onDispose;
  final Widget child;

  @override
  State<_LifecycleProbe> createState() => _LifecycleProbeState();
}

class _LifecycleProbeState extends State<_LifecycleProbe> {
  @override
  void initState() {
    super.initState();
    widget.onInit();
  }

  @override
  void dispose() {
    widget.onDispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => widget.child;
}
