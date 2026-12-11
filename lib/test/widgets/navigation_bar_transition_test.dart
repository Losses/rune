import 'dart:ui' show PointerDeviceKind;

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';

import '../../l10n/app_localizations.dart';
import '../../main.dart' show cafeMode;
import '../../providers/linux_custom_window_controls.dart';
import '../../providers/responsive_providers.dart';
import '../../providers/router_path.dart';
import '../../utils/router/history.dart';
import '../../utils/router/navigation.dart';
import '../../widgets/ax_reveal/widgets/reveal_effect_context.dart';
import '../../widgets/navigation_bar/flip_animation_manager.dart';
import '../../widgets/navigation_bar/flip_text.dart';
import '../../widgets/navigation_bar/flip_text_animation.dart';
import '../../widgets/navigation_bar/navigation_bar.dart';
import '../../widgets/navigation_bar/parent_link.dart';
import '../../widgets/navigation_bar/slibing_link.dart';
import '../../widgets/navigation_bar/utils/text_style_sheet.dart';
import '../../widgets/router/no_effect_page_route.dart';
import '../../widgets/router/router_animation.dart';
import '../../widgets/router/rune_with_navigation_bar_and_playback_controllor.dart';

Route<void> _route(RouteSettings settings) {
  late final NoEffectPageRoute<void> route;
  route = NoEffectPageRoute<void>(
    settings: settings,
    builder: (context) =>
        RouterAnimation(Center(child: Text('${settings.name}')), route: route),
  );
  return route;
}

Future<void> _pumpNavigationApp(
  WidgetTester tester, {
  bool disableAnimations = false,
}) async {
  tester.view.physicalSize = const Size(1200, 900);
  tester.view.devicePixelRatio = 1;
  addTearDown(tester.view.reset);
  cafeMode = false;
  $router.update('/library', null);
  $history.reset();

  final sizes = ScreenSizeProvider.withWriter(null, (_) async {});
  final responsive = ResponsiveProvider(sizes, () async => null);
  addTearDown(sizes.dispose);
  addTearDown(responsive.dispose);

  await tester.pumpWidget(
    MultiProvider(
      providers: [
        ChangeNotifierProvider<ScreenSizeProvider>.value(value: sizes),
        ChangeNotifierProvider<ResponsiveProvider>.value(value: responsive),
        ChangeNotifierProvider<RouterPathProvider>.value(value: $router),
        ChangeNotifierProvider<LinuxCustomWindowControlsProvider>.value(
          value: LinuxCustomWindowControlsProvider(),
        ),
      ],
      child: FluentApp(
        localizationsDelegates: AppLocalizations.localizationsDelegates,
        supportedLocales: AppLocalizations.supportedLocales,
        navigatorKey: runeWithNavigationBarAndPlaybackControllorNavigatorKey,
        navigatorObservers: [routerAnimationObserver],
        onGenerateRoute: _route,
        initialRoute: '/library',
        builder: (context, child) {
          final media = MediaQuery.of(context);
          return MediaQuery(
            data: media.copyWith(disableAnimations: disableAnimations),
            child: Overlay(
              initialEntries: [
                OverlayEntry(
                  builder: (context) => RevealEffectContext(
                    child: FlipAnimationManager(
                      child: ListenableBuilder(
                        listenable: $router,
                        builder: (context, _) => Column(
                          children: [
                            SizedBox(
                              height: 200,
                              child: NavigationBar(path: $router.path),
                            ),
                            Expanded(child: child!),
                          ],
                        ),
                      ),
                    ),
                  ),
                ),
              ],
            ),
          );
        },
      ),
    ),
  );
  await tester.pump(const Duration(seconds: 2));
}

Finder _flipTextByKey(String flipKey) => find.byWidgetPredicate(
  (widget) => widget is FlipText && widget.flipKey == flipKey,
);

bool _isFlipTextVisible(WidgetTester tester, String flipKey) {
  final visibility = tester.widget<Visibility>(
    find.descendant(
      of: _flipTextByKey(flipKey),
      matching: find.byType(Visibility),
    ),
  );
  return visibility.visible;
}

void main() {
  testWidgets(
    'reserves destination FlipText hidden synchronously on Frame 1 when '
    'navigating from /library to /artists',
    (tester) async {
      await _pumpNavigationApp(tester);
      final manager = tester.state<FlipAnimationManagerState>(
        find.byType(FlipAnimationManager),
      );

      final paintsBefore = manager.parkedFlightPaintCount;
      $push('/artists');
      // Frame 1: destination ParentLink is built hidden, _ParkedFlightPainter
      // paints the source title during Frame 1 to prevent a blank frame, and
      // the post-frame callback clears it as the overlay entry is scheduled.
      await tester.pump();
      expect(manager.isKeyHidden('title:/library'), isTrue);
      expect(manager.parkedFlightPaintCount, paintsBefore + 1);
      expect(manager.hasParkedFlight, isFalse);
      expect(_flipTextByKey('title:/library'), findsOneWidget);
      expect(_isFlipTextVisible(tester, 'title:/library'), isFalse);

      // Frame 2: overlay flight takes over without re-painting the parked copy.
      await tester.pump();
      expect(manager.hasParkedFlight, isFalse);
      expect(manager.parkedFlightPaintCount, paintsBefore + 1);
      expect(find.byType(FlipTextAnimation), findsOneWidget);
      final flight = tester.widget<FlipTextAnimation>(
        find.byType(FlipTextAnimation),
      );
      final flightTargetDx = flight.toPositions.position.dx;
      expect(_isFlipTextVisible(tester, 'title:/library'), isFalse);

      // After settle: flight is finished, destination is visible, and its
      // settled horizontal position matches the flight target.
      await tester.pumpAndSettle();
      expect(find.byType(FlipTextAnimation), findsNothing);
      expect(manager.isKeyHidden('title:/library'), isFalse);
      expect(_isFlipTextVisible(tester, 'title:/library'), isTrue);
      final settledDx = tester
          .getTopLeft(
            find.descendant(
              of: _flipTextByKey('title:/library'),
              matching: find.byType(Transform),
            ),
          )
          .dx;
      expect(flightTargetDx, settledDx);
    },
  );

  testWidgets(
    'interpolates RGB, alpha, and shadow smoothly mid-flight and completes '
    'cleanly by 350ms',
    (tester) async {
      const fromBase = Color.fromARGB(255, 220, 40, 40);
      const toBase = Color.fromARGB(255, 40, 120, 240);
      const fromGlow = Color.fromARGB(255, 0, 170, 255);

      await tester.pumpWidget(
        FluentApp(
          home: FlipAnimationManager(
            child: Stack(
              children: const [
                Positioned(
                  left: 20,
                  top: 120,
                  child: FlipText(
                    flipKey: 'from',
                    text: 'Library',
                    scale: 1,
                    color: fromBase,
                    alpha: 255,
                    glowColor: fromGlow,
                    glowRadius: 10,
                  ),
                ),
                Positioned(
                  left: 20,
                  top: 10,
                  child: FlipText(
                    flipKey: 'to',
                    text: 'Library',
                    scale: 5,
                    color: toBase,
                    alpha: 80,
                    glowColor: Colors.transparent,
                    glowRadius: 0,
                  ),
                ),
              ],
            ),
          ),
        ),
      );
      await tester.pump();

      final manager = tester.state<FlipAnimationManagerState>(
        find.byType(FlipAnimationManager),
      );
      bool? completed;
      final future = manager.flipAnimation('from', 'to').then((value) {
        completed = value;
      });

      // Post-frame callback inserts the overlay, next frame starts the ticker.
      await tester.pump();
      await tester.pump();
      expect(find.byType(FlipTextAnimation), findsOneWidget);

      // Mid-flight at 150ms.
      await tester.pump(const Duration(milliseconds: 150));
      final flyingText = tester.widget<Text>(
        find.descendant(
          of: find.byType(FlipTextAnimation),
          matching: find.byType(Text),
        ),
      );
      final color = flyingText.style!.color!;
      final fromColor = fromBase.withAlpha(255);
      final toColor = toBase.withAlpha(80);

      expect(color.r, lessThan(fromColor.r));
      expect(color.r, greaterThan(toColor.r));
      expect(color.g, greaterThan(fromColor.g));
      expect(color.g, lessThan(toColor.g));
      expect(color.b, greaterThan(fromColor.b));
      expect(color.b, lessThan(toColor.b));
      expect(color.a, lessThan(fromColor.a));
      expect(color.a, greaterThan(toColor.a));

      final shadows = flyingText.style!.shadows!;
      expect(shadows, hasLength(1));
      expect(shadows.single.blurRadius, greaterThan(0));
      expect(shadows.single.blurRadius, lessThan(10));

      // Deterministic completion by 350ms (duration is 300ms).
      await tester.pump(const Duration(milliseconds: 200));
      await tester.pump();
      await future;

      expect(completed, isTrue);
      expect(find.byType(FlipTextAnimation), findsNothing);
      expect(_isFlipTextVisible(tester, 'from'), isTrue);
      expect(_isFlipTextVisible(tester, 'to'), isTrue);
    },
  );

  testWidgets(
    'popping /artists -> /library reveals Rune with a fresh ParentLinkState '
    'and no leaked hover alpha while Library flies down',
    (tester) async {
      await _pumpNavigationApp(tester);
      $push('/artists');
      await tester.pumpAndSettle();

      final libraryParentFinder = find.byKey(
        const ValueKey<String>('parent:/library'),
      );
      expect(libraryParentFinder, findsOneWidget);
      final libraryParentState = tester.state<ParentLinkState>(
        libraryParentFinder,
      );

      // Hover over the right portion of "Library" so its alpha becomes 100
      // while remaining outside the narrower "Rune" bounds after popping.
      final libraryRect = tester.getRect(libraryParentFinder);
      final hoverPoint = Offset(
        libraryRect.right - 24,
        libraryRect.bottom - 12,
      );
      final mouse = await tester.createGesture(kind: PointerDeviceKind.mouse);
      addTearDown(mouse.removePointer);
      await mouse.addPointer(location: const Offset(1100, 800));
      await tester.pump();
      await mouse.moveTo(hoverPoint);
      await tester.pump();

      final hoveredFlipText = tester.widget<FlipText>(
        find.descendant(
          of: libraryParentFinder,
          matching: find.byType(FlipText),
        ),
      );
      expect(hoveredFlipText.alpha, 100);

      final manager = tester.state<FlipAnimationManagerState>(
        find.byType(FlipAnimationManager),
      );
      final libraryRestingPosition = tester.getTopLeft(
        find.descendant(
          of: _flipTextByKey('title:/library'),
          matching: find.byType(Transform),
        ),
      );

      // Pop back to /library.
      final paintsBeforePop = manager.parkedFlightPaintCount;
      expect($pop(), isTrue);
      await tester.pump();

      // Frame 1: parked flight painted the outgoing title during Frame 1 so
      // the header never flashes blank before the overlay takes over on Frame 2.
      expect(manager.parkedFlightPaintCount, paintsBeforePop + 1);
      expect(manager.hasParkedFlight, isFalse);

      final runeParentFinder = find.byKey(const ValueKey<String>('parent:/'));
      expect(runeParentFinder, findsOneWidget);
      final runeParentState = tester.state<ParentLinkState>(runeParentFinder);
      expect(runeParentState, isNot(same(libraryParentState)));

      // Outgoing "Library" ParentLink ignores pointer events and keeps its
      // FlipText hidden while exiting.
      expect(libraryParentFinder, findsOneWidget);
      final outgoingIgnorePointer = tester.widget<IgnorePointer>(
        find
            .ancestor(
              of: libraryParentFinder,
              matching: find.byType(IgnorePointer),
            )
            .first,
      );
      expect(outgoingIgnorePointer.ignoring, isTrue);
      expect(_isFlipTextVisible(tester, 'title:/library'), isFalse);

      final runeFlipText = tester.widget<FlipText>(
        find.descendant(of: runeParentFinder, matching: find.byType(FlipText)),
      );
      expect(runeFlipText.alpha, 80);

      final runeFadeFinder = find
          .ancestor(of: runeParentFinder, matching: find.byType(FadeTransition))
          .first;
      expect(
        tester.widget<FadeTransition>(runeFadeFinder).opacity.value,
        lessThan(1.0),
      );

      // Next frame clears the parked flight and starts the downward flight of
      // "Library" from its pre-pop resting position and hovered alpha (100).
      await tester.pump();
      expect(manager.hasParkedFlight, isFalse);
      final flight = tester.widget<FlipTextAnimation>(
        find.byType(FlipTextAnimation),
      );
      expect(flight.text, 'Library');
      expect(flight.fromPositions.position, libraryRestingPosition);
      expect((flight.fromStyles.color!.a * 255).round(), 100);

      // Mid-exit (50ms < 100ms): outgoing "Library" FlipText remains hidden.
      await tester.pump(const Duration(milliseconds: 50));
      expect(_isFlipTextVisible(tester, 'title:/library'), isFalse);

      // Mid-entrance (180ms): Rune is smoothly fading in.
      await tester.pump(const Duration(milliseconds: 130));
      final midOpacity = tester
          .widget<FadeTransition>(runeFadeFinder)
          .opacity
          .value;
      expect(midOpacity, greaterThan(0.0));
      expect(midOpacity, lessThan(1.0));

      // After settle: Rune is fully visible and Library flight is complete.
      await tester.pumpAndSettle();
      expect(find.byType(FlipTextAnimation), findsNothing);
      expect(runeParentFinder, findsOneWidget);
      expect(
        tester
            .widget<FlipText>(
              find.descendant(
                of: runeParentFinder,
                matching: find.byType(FlipText),
              ),
            )
            .alpha,
        80,
      );
    },
    variant: TargetPlatformVariant.only(TargetPlatform.linux),
  );

  testWidgets(
    'rapid push/pop mid-flight leaves no orphaned overlays and horizontal '
    'drags across SlibingLink do not trigger navigation',
    (tester) async {
      await _pumpNavigationApp(tester);

      // Rapidly push and pop mid-flight.
      $push('/artists');
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 50));

      $pop();
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 50));

      $push('/albums');
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 50));

      $pop();
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 50));

      $push('/artists');
      await tester.pumpAndSettle();

      expect($router.path, '/artists');
      expect(find.byType(FlipTextAnimation), findsNothing);
      for (final flipText in tester.widgetList<FlipText>(
        find.byType(FlipText),
      )) {
        final visibility = tester.widget<Visibility>(
          find.descendant(
            of: find.byWidget(flipText),
            matching: find.byType(Visibility),
          ),
        );
        expect(
          visibility.visible,
          isTrue,
          reason: 'FlipText ${flipText.flipKey} should be visible after settle',
        );
      }

      // Horizontal drag across a SlibingLink should scroll/ignore, not navigate.
      final albumsLink = find.widgetWithText(SlibingLink, 'Albums');
      expect(albumsLink, findsOneWidget);
      await tester.drag(albumsLink, const Offset(-80, 0));
      await tester.pumpAndSettle();
      expect($router.path, '/artists');

      // Normal tap still navigates as expected.
      await tester.tap(albumsLink);
      await tester.pumpAndSettle();
      expect($router.path, '/albums');
    },
  );

  testWidgets(
    'respects disableAnimations by skipping flight overlays and revealing '
    'destinations immediately',
    (tester) async {
      await _pumpNavigationApp(tester, disableAnimations: true);

      $push('/artists');
      await tester.pump();
      await tester.pump();

      expect(find.byType(FlipTextAnimation), findsNothing);
      expect(_flipTextByKey('title:/library'), findsOneWidget);
      expect(_isFlipTextVisible(tester, 'title:/library'), isTrue);

      expect($pop(), isTrue);
      await tester.pump();
      await tester.pump();

      expect(find.byType(FlipTextAnimation), findsNothing);
      expect(find.byKey(const ValueKey<String>('parent:/')), findsOneWidget);
      expect(_isFlipTextVisible(tester, 'title:/'), isTrue);
    },
  );

  testWidgets(
    'pushing /settings -> /settings/library fades all sibling links in '
    'smoothly without build-phase exceptions or Frame-1 pop-in',
    (tester) async {
      await _pumpNavigationApp(tester);
      $push('/settings');
      await tester.pumpAndSettle();

      $push('/settings/library');
      await tester.pump();
      expect(tester.takeException(), isNull);

      final siblingFades = find.descendant(
        of: find.byType(SlibingLink),
        matching: find.byType(FadeTransition),
      );
      expect(siblingFades, findsWidgets);
      for (final fade in tester.widgetList<FadeTransition>(siblingFades)) {
        expect(fade.opacity.value, lessThan(1.0));
      }

      // Frame 2 mounts the FlipTextAnimation overlay; then advance past the
      // capped stagger (285ms max delay + 220ms fade = 505ms) and 300ms flight.
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 550));
      await tester.pump();

      expect(tester.takeException(), isNull);
      expect(find.byType(FlipTextAnimation), findsNothing);
      for (final fade in tester.widgetList<FadeTransition>(siblingFades)) {
        expect(fade.opacity.value, 1.0);
      }
    },
  );

  testWidgets(
    'clamps large frame deltas in FlipTextAnimation so a 240ms stall does not '
    'consume the 300ms flight clock',
    (tester) async {
      bool completed = false;
      const fromPos = Offset(100, 100);
      const toPos = Offset.zero;
      const baseStyle = TextStyle(fontSize: 17, color: Color(0xFFFFFFFF));

      await tester.pumpWidget(
        FluentApp(
          home: Builder(
            builder: (context) => Stack(
              children: [
                FlipTextAnimation(
                  fromPositions: FlipTextPositions(
                    context: context,
                    position: fromPos,
                  ),
                  toPositions: FlipTextPositions(
                    context: context,
                    position: toPos,
                  ),
                  fromStyles: const FlipTextStyles(
                    text: 'Settings',
                    scale: 1.0,
                    fontWeight: 400,
                    color: Color(0xFFFFFFFF),
                    textStyle: baseStyle,
                  ),
                  toStyles: const FlipTextStyles(
                    text: 'Settings',
                    scale: 5.0,
                    fontWeight: 400,
                    color: Color(0x50FFFFFF),
                    textStyle: baseStyle,
                  ),
                  text: 'Settings',
                  maxFrameDelta: const Duration(milliseconds: 33),
                  onAnimationComplete: () {
                    completed = true;
                  },
                ),
              ],
            ),
          ),
        ),
      );

      // First tick records the baseline timestamp at progress 0.0.
      await tester.pump();
      expect(completed, isFalse);

      // Simulate a 240ms main-thread stall; delta must clamp to 33ms (11%).
      await tester.pump(const Duration(milliseconds: 240));
      expect(completed, isFalse);

      const curve = Cubic(0.55, 0.55, 0.0, 1.0);
      final expectedT = curve.transform(33 / 300);
      final expectedPos = Offset.lerp(fromPos, toPos, expectedT)!;

      final positioned = tester.widget<Positioned>(
        find.descendant(
          of: find.byType(FlipTextAnimation),
          matching: find.byType(Positioned),
        ),
      );
      expect(positioned.left, closeTo(expectedPos.dx, 0.5));
      expect(positioned.top, closeTo(expectedPos.dy, 0.5));

      final transform = tester.widget<Transform>(
        find.descendant(
          of: find.byType(FlipTextAnimation),
          matching: find.byType(Transform),
        ),
      );
      final currentScale = transform.transform.getMaxScaleOnAxis();
      expect(currentScale, greaterThan(1.0));
      expect(currentScale, lessThan(1.5));

      // Pump 16ms frames: 16 * 16ms = 256ms (total clamped = 289ms < 300ms).
      for (int i = 0; i < 16; i++) {
        await tester.pump(const Duration(milliseconds: 16));
      }
      expect(completed, isFalse);

      // One more 16ms frame crosses 300ms of clamped time (305ms) and completes.
      await tester.pump(const Duration(milliseconds: 16));
      expect(completed, isTrue);
    },
  );
}
