import 'dart:async';

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';

import '../../providers/responsive_providers.dart';
import '../../screens/settings_laboratory/tvos_probes/tvos_probe_channel.dart';
import '../../screens/settings_laboratory/tvos_probes/tvos_probe_page.dart';
import '../../screens/settings_laboratory/tvos_probes/tvos_probes_gate.dart';
import '../../utils/platform.dart';

const _probeChannel = MethodChannel('rune_gl_texture/tvos_probe');
const _glChannel = MethodChannel('rune_gl_texture');

/// One call the page made, in the order the native side received it.
class _Call {
  _Call(this.method, this.arguments);

  /// The method, with `gl.` in front of the texture plugin's.
  final String method;
  final Map<Object?, Object?> arguments;

  @override
  String toString() => '$method$arguments';
}

/// The native probe and the texture plugin, answering like the real ones and
/// keeping every call.
class _FakeNative {
  final calls = <_Call>[];
  int _lastSession = 0;
  int _lastTexture = 0;
  int _lastInputsSession = 0;
  int _lastGeneration = 0;

  /// While set, `createDebugTexture` does not answer.
  Completer<void>? holdCreate;

  /// While set, `publishInputs` does not answer.
  Completer<void>? holdPublish;

  Future<Object?> _probe(MethodCall call) async {
    final arguments = (call.arguments as Map<Object?, Object?>?) ?? const {};
    calls.add(_Call(call.method, arguments));
    switch (call.method) {
      case 'beginSession':
        return {'session': ++_lastSession};
      case 'createDebugTexture':
        await holdCreate?.future;
        return ++_lastTexture;
      case 'publishInputs':
        await holdPublish?.future;
        final session = arguments['session'] as int;
        return {
          'session': session == 0 ? ++_lastInputsSession : session,
          'snapshotGeneration': ++_lastGeneration,
        };
      case 'clearInputs':
        return true;
      default:
        return null;
    }
  }

  Future<Object?> _gl(MethodCall call) async {
    final arguments = (call.arguments as Map<Object?, Object?>?) ?? const {};
    calls.add(_Call('gl.${call.method}', arguments));
    return call.method == 'create' ? ++_lastTexture : null;
  }

  void install(WidgetTester tester) {
    final messenger = tester.binding.defaultBinaryMessenger;
    messenger.setMockMethodCallHandler(_probeChannel, _probe);
    messenger.setMockMethodCallHandler(_glChannel, _gl);
    addTearDown(() {
      messenger.setMockMethodCallHandler(_probeChannel, null);
      messenger.setMockMethodCallHandler(_glChannel, null);
    });
  }

  List<String> get methods => [for (final call in calls) call.method];

  /// The positions of the calls of [method] whose [key] argument is [value].
  List<int> positions(String method, String key, Object value) => [
    for (final (index, call) in calls.indexed)
      if (call.method == method && call.arguments[key] == value) index,
  ];

  /// The positions of the `mark` calls whose text starts with [prefix].
  List<int> marks(String prefix) => [
    for (final (index, call) in calls.indexed)
      if (call.method == 'mark' &&
          (call.arguments['text'] as String).startsWith(prefix))
        index,
  ];
}

Future<void> _pumpFrames(WidgetTester tester, [int frames = 12]) async {
  for (var frame = 0; frame < frames; frame += 1) {
    await tester.pump(const Duration(milliseconds: 16));
  }
}

/// The providers the page's frame reads, around [home].
Widget _host(Widget home) => MultiProvider(
  providers: [
    ChangeNotifierProvider(
      create: (_) => ScreenSizeProvider.withWriter(null, (_) async {}),
    ),
    ChangeNotifierProvider(
      create: (context) => ResponsiveProvider(
        context.read<ScreenSizeProvider>(),
        () async => null,
      ),
    ),
  ],
  child: FluentApp(home: home),
);

Widget _page(Key key) => _host(
  TvosProbePage(key: key, probe: const TvosProbeChannel(_probeChannel)),
);

Future<_FakeNative> _setUp(WidgetTester tester) async {
  tester.view.devicePixelRatio = 1;
  tester.view.physicalSize = const Size(1920, 1080);
  addTearDown(tester.view.reset);
  return _FakeNative()..install(tester);
}

void main() {
  setUp(() {
    debugIsTvOS = true;
    debugTvosProbesDefine = true;
  });
  tearDown(() {
    debugIsTvOS = null;
    debugTvosProbesDefine = null;
  });

  testWidgets('leaving during a start releases what the start made, once', (
    tester,
  ) async {
    final native = await _setUp(tester);
    final create = Completer<void>();
    native.holdCreate = create;

    await tester.pumpWidget(_page(const ValueKey('page')));
    await _pumpFrames(tester);
    expect(native.methods.last, 'createDebugTexture');

    await tester.pumpWidget(_host(const SizedBox.shrink()));
    await _pumpFrames(tester);
    // The start has not answered, and nothing is released ahead of it.
    expect(native.methods.last, 'createDebugTexture');

    create.complete();
    await _pumpFrames(tester);

    expect(native.methods, [
      'beginSession',
      'mark',
      'mark',
      'createDebugTexture',
      'disposeDebugTexture',
      'mark',
      'mark',
      'endSession',
    ]);
    expect(native.positions('disposeDebugTexture', 'textureId', 1), [4]);
    expect(native.marks('stopped P1 texture'), [5]);
    expect(native.marks('page leave'), [6]);
    expect(native.positions('endSession', 'session', 1), [7]);
  });

  testWidgets('a page left before its turn begins no session', (tester) async {
    final native = await _setUp(tester);
    final create = Completer<void>();
    native.holdCreate = create;

    await tester.pumpWidget(_page(const ValueKey('first')));
    await _pumpFrames(tester);
    // The first page is leaving and still holds the queue when the second
    // comes and goes.
    await tester.pumpWidget(_page(const ValueKey('second')));
    await tester.pumpWidget(_host(const SizedBox.shrink()));
    create.complete();
    await _pumpFrames(tester);

    expect(
      native.methods.where((method) => method == 'beginSession').length,
      1,
    );
    expect(native.methods.last, 'endSession');
    expect(native.positions('endSession', 'session', 1).length, 1);
  });

  testWidgets(
    'entering again at once waits for the page that left, whose late frame '
    'calls nothing more',
    (tester) async {
      final native = await _setUp(tester);

      await tester.pumpWidget(_page(const ValueKey('first')));
      await _pumpFrames(tester);
      await tester.tap(find.text('P3 validation'));
      await _pumpFrames(tester);
      expect(
        native.positions('gl.markFrameAvailable', 'textureId', 2),
        isNotEmpty,
      );

      // A frame of the first page is in flight when it is replaced.
      final publish = Completer<void>();
      native.holdPublish = publish;
      await _pumpFrames(tester, 3);
      expect(native.methods.last, 'publishInputs');
      final heldAt = native.calls.length - 1;

      await tester.pumpWidget(_page(const ValueKey('second')));
      await _pumpFrames(tester);
      native.holdPublish = null;
      publish.complete();
      await _pumpFrames(tester);

      // The first page released its scene exactly once, after which nothing
      // was called for it.
      final disposed = native.positions('gl.dispose', 'textureId', 2);
      final cleared = native.positions('clearInputs', 'session', 1);
      final stopped = native.marks('stopped P3 validation');
      expect(disposed.length, 1);
      expect(cleared.length, 1);
      expect(stopped.length, 1);
      expect(disposed.single, greaterThan(heldAt));
      expect(cleared.single, greaterThan(disposed.single));
      expect(stopped.single, greaterThan(cleared.single));
      expect(
        native.positions('publishInputs', 'session', 1).last,
        lessThanOrEqualTo(heldAt),
      );
      expect(
        native.positions('gl.markFrameAvailable', 'textureId', 2).last,
        lessThan(heldAt),
      );

      // The second page began only after the first had ended its session.
      final ended = native.positions('endSession', 'session', 1);
      final begun = [
        for (final (index, method) in native.methods.indexed)
          if (method == 'beginSession') index,
      ];
      expect(ended.length, 1);
      expect(ended.single, greaterThan(stopped.single));
      expect(begun.length, 2);
      expect(begun.last, greaterThan(ended.single));
      expect(find.byType(Texture), findsOneWidget);

      await tester.pumpWidget(_host(const SizedBox.shrink()));
      await _pumpFrames(tester);

      // Each of the three runs was stopped once, and both sessions ended.
      expect(native.marks('start ').length, 3);
      expect(native.marks('stopped ').length, 3);
      expect(native.positions('disposeDebugTexture', 'textureId', 1).length, 1);
      expect(native.positions('disposeDebugTexture', 'textureId', 3).length, 1);
      expect(native.positions('endSession', 'session', 2).length, 1);
      expect(native.methods.last, 'endSession');
    },
  );

  testWidgets('a scene whose first inputs are refused clears none', (
    tester,
  ) async {
    final native = await _setUp(tester);
    await tester.pumpWidget(_page(const ValueKey('page')));
    await _pumpFrames(tester);

    final messenger = tester.binding.defaultBinaryMessenger;
    messenger.setMockMethodCallHandler(_probeChannel, (call) async {
      if (call.method == 'publishInputs') {
        native.calls.add(_Call(call.method, const {}));
        throw PlatformException(code: 'PUBLISH_FAILED', message: 'returned -3');
      }
      return native._probe(call);
    });
    await tester.tap(find.text('P3 validation'));
    await _pumpFrames(tester);

    expect(native.methods, contains('publishInputs'));
    expect(native.methods, isNot(contains('clearInputs')));
    expect(native.methods, isNot(contains('gl.create')));
    expect(native.marks('stopped P3 validation').length, 1);
    expect(find.textContaining('P3 validation failed'), findsOneWidget);

    await tester.pumpWidget(_host(const SizedBox.shrink()));
    await _pumpFrames(tester);
    expect(native.methods, isNot(contains('clearInputs')));
    expect(native.methods.last, 'endSession');
  });
}
