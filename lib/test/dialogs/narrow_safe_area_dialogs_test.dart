import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:provider/single_child_widget.dart';
import 'package:rune/bindings/bindings.dart' hide WalSelfTestResult;
import 'package:rune/l10n/app_localizations.dart';
import 'package:rune/providers/app_scale.dart';
import 'package:rune/providers/broadcast.dart';
import 'package:rune/providers/library_home.dart';
import 'package:rune/providers/library_open_state.dart';
import 'package:rune/providers/playlist.dart';
import 'package:rune/providers/request_capabilities.dart';
import 'package:rune/providers/responsive_providers.dart';
import 'package:rune/providers/status.dart';
import 'package:rune/screens/settings_laboratory/widgets/settings/fs_self_test_settings.dart';
import 'package:rune/screens/settings_log/widgets/log_detail_dialog.dart';
import 'package:rune/screens/settings_neighbors/utils/show_fingerprint_quiz_dialog.dart';
import 'package:rune/utils/api/run_fs_self_test.dart';
import 'package:rune/utils/dialogs/add_library/add_library_guide.dart';
import 'package:rune/utils/dialogs/information/confirm.dart';
import 'package:rune/utils/dialogs/information/error.dart';
import 'package:rune/utils/dialogs/information/information.dart';
import 'package:rune/utils/dialogs/play_queue_dialog.dart';
import 'package:rune/utils/dialogs/settings/show_language_picker_dialog.dart';
import 'package:rune/utils/dialogs/settings/show_library_home_dialog.dart';
import 'package:rune/utils/dialogs/settings/show_theme_color_picker_dialog.dart';
import 'package:rune/utils/dialogs/unavailable_dialog_on_band.dart';
import 'package:rune/utils/router/navigation.dart';
import 'package:rune/widgets/app_viewport.dart';
import 'package:rune/widgets/rune_clickable.dart';

/// The iPhone Duo folded, in points: 466 x 678 with 84 pt kept clear at the
/// right (the status bar and sensor area; the hinge is on the left).
const _screen = Size(1398, 2034);
const _safeRight = 466.0 - 84.0;

typedef _Open = void Function(BuildContext context);

class _LocalLibrary extends ChangeNotifier implements LibraryOpenStateProvider {
  @override
  bool get isRemoteControl => false;

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

class _Broadcast extends ChangeNotifier implements BroadcastProvider {
  @override
  bool get isLoadingPairedServers => false;

  @override
  List<ClientSummary> get pairedServers => const [];

  @override
  Future<void> fetchPairedServers() async {}

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

/// Pumps the app the way it runs on the folded Duo: the automatic scale under
/// [AppViewport], with [rightPadding] physical pixels kept clear at the right.
Future<(ResponsiveProvider, AppScaleProvider)> _pump(
  WidgetTester tester, {
  required double rightPadding,
  double bottomPadding = 0,
  Size screen = _screen,
  required Widget home,
  List<SingleChildWidget> providers = const [],
}) async {
  tester.view.devicePixelRatio = 3;
  tester.view.physicalSize = screen;
  final padding = FakeViewPadding(right: rightPadding, bottom: bottomPadding);
  tester.view.viewPadding = padding;
  tester.view.padding = padding;
  addTearDown(tester.view.reset);
  final scale = AppScaleProvider(
    read: () async => AppScaleProvider.automatic,
    write: (_) async {},
    supportsAutomatic: true,
  );
  await scale.initialize();
  addTearDown(scale.dispose);
  final sizes = ScreenSizeProvider.withWriter(scale, (_) async {});
  final responsive = ResponsiveProvider(sizes, () async => null);
  addTearDown(sizes.dispose);
  addTearDown(responsive.dispose);
  await tester.pumpWidget(
    MultiProvider(
      providers: [
        ChangeNotifierProvider.value(value: scale),
        ChangeNotifierProvider.value(value: sizes),
        ChangeNotifierProvider.value(value: responsive),
        ...providers,
      ],
      child: FluentApp(
        builder: (context, child) => AppViewport(child: child!),
        localizationsDelegates: AppLocalizations.localizationsDelegates,
        supportedLocales: AppLocalizations.supportedLocales,
        home: Builder(builder: (context) => home),
      ),
    ),
  );
  await tester.pump(const Duration(seconds: 2));
  return (responsive, scale);
}

Future<void> _open(WidgetTester tester, _Open open) async {
  await tester.tap(find.text('open'));
  await tester.pumpAndSettle();
}

Widget _opener(_Open open) => Builder(
  builder: (context) =>
      Button(child: const Text('open'), onPressed: () => open(context)),
);

/// The scroll position of the dialog frame along [axis]. The frame's own scroll
/// views come before those of the dialog in it.
ScrollPosition _frameScroll(
  WidgetTester tester, [
  Axis axis = Axis.horizontal,
]) {
  final scrollable = find.descendant(
    of: find.byType(ScrollableDialogFrame),
    matching: find.byType(Scrollable),
  );
  for (final element in scrollable.evaluate()) {
    final state = (element as StatefulElement).state as ScrollableState;
    if (state.position.axis == axis) return state.position;
  }
  throw StateError('no ${axis.name} scrollable in the frame');
}

void _openLogDetail(BuildContext context, String detail) => $showModal<bool>(
  context,
  (context, close) => LogDetailDialog(
    logs: [
      for (var id = 1; id <= 3; id++)
        LogDetail(
          id: id,
          level: LogDetailLevel.error,
          domain: 'scan',
          detail: detail,
          date: 0,
        ),
    ],
    initialIndex: 1,
    onClose: () => close(false),
  ),
  contentScrolls: true,
);

/// Dialogs with more content than the folded Duo has room for, and a short one.
final _tallDialogs = <String, (_Open, List<SingleChildWidget>)>{
  'information': (
    (context) => showInformationDialog(
      context: context,
      title: 'Title',
      subtitle: 'A subtitle.',
    ),
    const [],
  ),
  'error': (
    (context) => showErrorDialog(
      context: context,
      title: 'Title',
      errorMessage: 'What went wrong. ' * 60,
    ),
    const [],
  ),
  'log detail': (
    (context) => _openLogDetail(context, 'What went wrong. ' * 60),
    const [],
  ),
  'library home': (
    showLibraryHomeDialog,
    [
      ChangeNotifierProvider(
        create: (_) => LibraryHomeProvider(readStored: () async => null),
      ),
    ],
  ),
  'language': (showLanguagePickerDialog, const []),
  'theme color': (
    (context) => showThemeColorPickerDialog(
      context,
      selectedColor: null,
      onSelectColor: (_) {},
    ),
    const [],
  ),
  'add-library guide': (showAddLibraryGuide, const []),
};

final _dialogs = <String, (_Open, List<SingleChildWidget>)>{
  'information': (
    (context) => showInformationDialog(
      context: context,
      title: 'Title',
      subtitle: 'A subtitle that is long enough to wrap in a small window.',
    ),
    const [],
  ),
  'confirm': (
    (context) => showConfirmDialog(
      context: context,
      title: 'Title',
      subtitle: 'A subtitle that is long enough to wrap in a small window.',
      yesLabel: 'Yes',
      noLabel: 'No',
    ),
    const [],
  ),
  'error': (
    (context) => showErrorDialog(
      context: context,
      title: 'Title',
      errorMessage: 'Something went wrong in a way that needs some words.',
    ),
    const [],
  ),
  'log detail': (
    (context) => _openLogDetail(
      context,
      'A long detail of what went wrong while scanning.',
    ),
    const [],
  ),
  'play queue': (
    (context) => showPlayQueueDialog(context, playOnDialog: (_) async {}),
    [
      ChangeNotifierProvider(create: (_) => PlaylistProvider()),
      ChangeNotifierProvider(create: (_) => PlaybackStatusProvider()),
      ChangeNotifierProvider(create: (_) => RequestCapabilitiesProvider()),
      ChangeNotifierProvider<LibraryOpenStateProvider>(
        create: (_) => _LocalLibrary(),
      ),
    ],
  ),
  'filesystem self-test': (
    (context) => $showModal<void>(
      context,
      (context, close) => FsSelfTestDialog(
        path: '/storage/emulated/0/Music',
        $close: close,
        run: (path, {onProgress}) async => const FsSelfTestResult(
          outcome: FsSelfTestOutcome.passed,
          layers: [
            FsSelfTestLayerResult(
              layer: 'Dart file I/O',
              outcome: FsSelfTestLayerOutcome.passed,
              elapsedMs: 12,
              detail: 'Wrote and read a 1 MiB file.',
            ),
          ],
          walProbe: WalSelfTestResult(supported: true, detail: 'WAL works.'),
        ),
      ),
      contentScrolls: true,
    ),
    const [],
  ),
};

void main() {
  group('folded iPhone Duo with 84 pt kept clear at the right', () {
    for (final entry in _dialogs.entries) {
      testWidgets('the ${entry.key} dialog stays in the safe area', (
        tester,
      ) async {
        final (responsive, scale) = await _pump(
          tester,
          rightPadding: 252,
          home: _opener(entry.value.$1),
          providers: entry.value.$2,
        );
        expect(responsive.currentDeviceType, DeviceType.zune);
        expect(scale.scaleFactor, closeTo(466 / 340, 1e-9));
        await _open(tester, entry.value.$1);
        expect(tester.takeException(), isNull);

        final dialog = find.byType(ContentDialog);
        expect(dialog, findsOneWidget);
        final rect = tester.getRect(dialog);
        expect(rect.left, greaterThanOrEqualTo(0));
        expect(rect.right, lessThanOrEqualTo(_safeRight + 0.01));

        final actions = find.descendant(
          of: dialog,
          matching: find.byWidgetPredicate(
            (widget) =>
                widget is Button ||
                widget is FilledButton ||
                widget is RuneClickable,
          ),
        );
        expect(actions, findsWidgets);
        for (final action in actions.evaluate()) {
          final finder = find.byWidget(action.widget);
          final box = tester.getRect(finder.first);
          expect(box.left, greaterThanOrEqualTo(0), reason: '$finder');
          expect(
            box.right,
            lessThanOrEqualTo(_safeRight + 0.01),
            reason: '$finder',
          );
          // Reachable without scrolling it into view.
          expect(finder.hitTestable(), findsWidgets, reason: '$finder');
        }
        expect(_frameScroll(tester).maxScrollExtent, 0);
        expect(tester.takeException(), isNull);
      });
    }
  });

  for (final (orientation, screen, right, bottom) in const [
    ('portrait', _screen, 252.0, 102.0),
    ('landscape', Size(2034, 1398), 252.0, 102.0),
  ]) {
    for (final entry in _tallDialogs.entries) {
      testWidgets(
        'the title and buttons of the ${entry.key} dialog stay in view '
        'on a folded iPhone Duo in $orientation',
        (tester) async {
          final (open, providers) = entry.value;
          await _pump(
            tester,
            screen: screen,
            rightPadding: right,
            bottomPadding: bottom,
            home: _opener(open),
            providers: providers,
          );
          await _open(tester, open);
          expect(tester.takeException(), isNull);
          expect(_frameScroll(tester, Axis.vertical).maxScrollExtent, 0);

          final dialog = find.byType(ContentDialog);
          final rect = tester.getRect(dialog);
          expect(rect.top, greaterThanOrEqualTo(0));
          expect(rect.bottom, lessThanOrEqualTo((screen.height - bottom) / 3));
          for (final action in tester.widget<ContentDialog>(dialog).actions!) {
            final button = find.byWidget(action);
            expect(
              tester.getRect(button).bottom,
              lessThanOrEqualTo((screen.height - bottom) / 3),
            );
            expect(
              find
                  .descendant(
                    of: button,
                    matching: find.byType(Text),
                    matchRoot: true,
                  )
                  .hitTestable(),
              findsWidgets,
            );
          }
        },
        variant: TargetPlatformVariant.only(TargetPlatform.iOS),
      );
    }
  }

  for (final (orientation, screen) in const [
    ('portrait', _screen),
    ('landscape', Size(2034, 1398)),
  ]) {
    for (final step in ['devices', 'libraries']) {
      testWidgets(
        'a drag on the $step of the add-library guide reaches the last one on '
        'a folded iPhone Duo in $orientation',
        (tester) async {
          void open(BuildContext context) => showAddLibraryGuide(
            context,
            dependencies: AddLibraryGuideDependencies(
              pairedDevices: [
                for (var i = 0; i < 8; i++)
                  ClientSummary(
                    alias: 'Device $i',
                    fingerprint: 'device-$i',
                    deviceModel: 'Desktop',
                    status: ClientStatus.approved,
                  ),
              ],
              loadLibraries: (_) async => ListPeerLibrariesResponse(
                libraries: [
                  for (var i = 0; i < 8; i++)
                    PeerLibrary(
                      libraryId: 'library-$i',
                      alias: 'Library $i',
                      added: false,
                      connection: DeviceConnectionLevel.view,
                      sync: DeviceSyncLevel.pull,
                      kind: PeerLibraryKind.native,
                    ),
                ],
                canControl: false,
              ),
            ),
          );
          await _pump(
            tester,
            screen: screen,
            rightPadding: 252,
            bottomPadding: 102,
            home: _opener(open),
            providers: [
              ChangeNotifierProvider<BroadcastProvider>(
                create: (_) => _Broadcast(),
              ),
            ],
          );
          await _open(tester, open);
          Future<void> choose(String text, {bool confirm = true}) async {
            for (final label in [text, if (confirm) 'Confirm']) {
              await tester.ensureVisible(find.text(label));
              await tester.pumpAndSettle();
              await tester.tap(find.text(label));
              await tester.pumpAndSettle();
            }
          }

          await choose('Rune device', confirm: false);
          if (step == 'libraries') await choose('Device 0');
          final (first, last) = step == 'libraries'
              ? ('Library 0', 'Library 7')
              : ('Device 0', 'Add manually');
          expect(find.text(last).hitTestable(), findsNothing);
          final from = tester.getCenter(find.text(first));
          for (var i = 0; i < 8; i++) {
            await tester.flingFrom(from, const Offset(0, -200), 1000);
            await tester.pumpAndSettle();
          }
          expect(find.text(last).hitTestable(), findsOneWidget);
          expect(tester.takeException(), isNull);
        },
        variant: TargetPlatformVariant.only(TargetPlatform.iOS),
      );
    }
  }

  testWidgets('the log detail dialog is as high as its text, up to a limit', (
    tester,
  ) async {
    Future<double> cardHeight(String detail) async {
      void open(BuildContext context) => _openLogDetail(context, detail);
      await _pump(tester, rightPadding: 252, home: _opener(open));
      await _open(tester, open);
      expect(tester.takeException(), isNull);
      final card = find.descendant(
        of: find.byType(ContentDialog),
        matching: find.byType(DecoratedBox),
      );
      final height = tester.getSize(card.first).height;
      final next = tester.getRect(find.widgetWithText(Button, 'Next'));
      final close = tester.getRect(find.widgetWithText(FilledButton, 'Close'));
      // Side by side or on two rows, they do not touch.
      expect(next.inflate(3).overlaps(close.inflate(3)), isFalse);
      await tester.tap(find.widgetWithText(FilledButton, 'Close'));
      await tester.pumpAndSettle();
      return height;
    }

    final short = await cardHeight('Short.');
    final long = await cardHeight('What went wrong. ' * 60);
    expect(short, lessThan(long));
    expect(long, 320);
  });

  for (final (name, open) in <(String, _Open)>[
    (
      'a failed pairing',
      (context) => showFingerprintQuizDialog(
        context,
        '192.0.2.1:7863',
        loadFingerprint: (_) async =>
            throw Exception('Connection failed. ' * 60),
      ),
    ),
    (
      'a failed filesystem self-test',
      (context) => $showModal<void>(
        context,
        (context, close) => FsSelfTestDialog(
          path: '/storage/emulated/0/Music',
          $close: close,
          run: (path, {onProgress}) async =>
              throw Exception('Connection failed. ' * 60),
        ),
        contentScrolls: true,
      ),
    ),
  ]) {
    testWidgets('the long error of $name can be scrolled to its end', (
      tester,
    ) async {
      await _pump(tester, rightPadding: 252, home: _opener(open));
      await _open(tester, open);
      expect(tester.takeException(), isNull);
      final error = find.textContaining('Connection failed.');
      final scrollable = Scrollable.of(tester.element(error));
      final frame = _frameScroll(tester, Axis.vertical);
      expect(scrollable.position, isNot(same(frame)));
      expect(frame.maxScrollExtent, 0);
      expect(scrollable.position.maxScrollExtent, greaterThan(0));
      scrollable.position.jumpTo(scrollable.position.maxScrollExtent);
      await tester.pump();
      final button = tester.getRect(find.byType(Button).last);
      expect(tester.getRect(error).bottom, lessThanOrEqualTo(button.top));
    });
  }

  testWidgets('below the frame floor the dialog scrolls and keeps its state', (
    tester,
  ) async {
    final controller = TextEditingController();
    final focus = FocusNode();
    addTearDown(controller.dispose);
    addTearDown(focus.dispose);
    void open(BuildContext context) => $showModal<void>(
      context,
      (context, close) => ContentDialog(
        title: const Text('Create playlist'),
        content: TextBox(controller: controller, focusNode: focus),
        actions: [
          Button(onPressed: () => close(null), child: const Text('Cancel')),
        ],
      ),
    );
    // 1000 physical pixels kept clear leaves a safe area narrower than the
    // 240 pt floor once the app is scaled.
    await _pump(tester, rightPadding: 1000, home: _opener(open));
    await _open(tester, open);
    expect(tester.takeException(), isNull);
    await tester.enterText(find.byType(EditableText), 'draft');
    await tester.pump();
    final state = tester.state(find.byType(EditableText));
    final frame = _frameScroll(tester);
    expect(
      frame.maxScrollExtent,
      moreOrLessEquals(dialogMinimumViewportWidth - frame.viewportDimension),
    );
    expect(frame.maxScrollExtent, greaterThan(0));

    // Widening the safe area back above the floor keeps the same subtree.
    tester.view.viewPadding = const FakeViewPadding(right: 252);
    tester.view.padding = const FakeViewPadding(right: 252);
    await tester.pump(const Duration(seconds: 2));
    expect(tester.takeException(), isNull);
    expect(tester.state(find.byType(EditableText)), same(state));
    expect(controller.text, 'draft');
    expect(focus.hasFocus, isTrue);
    expect(_frameScroll(tester).maxScrollExtent, 0);
    expect(find.text('Cancel'), findsOneWidget);
  });
}
