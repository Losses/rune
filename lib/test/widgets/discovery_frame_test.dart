import 'dart:async';
import 'dart:typed_data';

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:rinf/rinf.dart';
import 'package:rune/bindings/bindings.dart';
import 'package:rune/widgets/router/discovery_frame.dart';

RustSignalPack<IncommingClientPermissionNotification> _notification(
  String fingerprint,
) => RustSignalPack(
  IncommingClientPermissionNotification(
    user: ClientSummary(
      alias: 'Phone',
      fingerprint: fingerprint,
      deviceModel: 'Mobile',
      status: ClientStatus.pending,
    ),
  ),
  Uint8List(0),
);

void main() {
  testWidgets(
    'only the active route DiscoveryFrame handles incoming pairing notifications',
    (tester) async {
      final controller =
          StreamController<
            RustSignalPack<IncommingClientPermissionNotification>
          >.broadcast();
      addTearDown(controller.close);

      final handledBy = <String>[];
      final navigatorKey = GlobalKey<NavigatorState>();

      await tester.pumpWidget(
        FluentApp(
          navigatorKey: navigatorKey,
          home: DiscoveryFrame(
            const SizedBox(),
            notifications: controller.stream,
            onReview: (_, client) => handledBy.add('root:${client.fingerprint}'),
          ),
        ),
      );

      navigatorKey.currentState!.push(
        FluentPageRoute<void>(
          builder: (_) => DiscoveryFrame(
            const SizedBox(),
            notifications: controller.stream,
            onReview: (_, client) =>
                handledBy.add('second:${client.fingerprint}'),
          ),
        ),
      );
      await tester.pumpAndSettle();

      controller.add(_notification('fp-active-route'));
      await tester.pump();
      expect(handledBy, ['second:fp-active-route']);

      navigatorKey.currentState!.pop();
      await tester.pumpAndSettle();

      // After popping the second route, its subscription must be cancelled and
      // only the root route handles the next device notification.
      controller.add(_notification('fp-after-pop'));
      await tester.pump();
      expect(handledBy, ['second:fp-active-route', 'root:fp-after-pop']);
    },
  );

  testWidgets(
    'queues and presents incoming pairing notifications sequentially even when another modal is open',
    (tester) async {
      final controller =
          StreamController<
            RustSignalPack<IncommingClientPermissionNotification>
          >.broadcast();
      addTearDown(controller.close);

      final navigatorKey = GlobalKey<NavigatorState>();
      final completers = <String, Completer<void>>{};
      final reviewed = <String>[];

      await tester.pumpWidget(
        FluentApp(
          navigatorKey: navigatorKey,
          home: DiscoveryFrame(
            const SizedBox(),
            notifications: controller.stream,
            onReview: (_, client) {
              reviewed.add(client.fingerprint);
              final completer = Completer<void>();
              completers[client.fingerprint] = completer;
              return completer.future;
            },
          ),
        ),
      );

      // Open an unrelated root modal dialog (such as Edit Device Information)
      // so the DiscoveryFrame route is no longer current.
      unawaited(
        showDialog<void>(
          context: navigatorKey.currentContext!,
          builder: (_) => const ContentDialog(
            title: Text('Edit Device Information'),
            content: Text('Other modal'),
          ),
        ),
      );
      await tester.pumpAndSettle();
      expect(find.text('Edit Device Information'), findsOneWidget);

      // Incoming notifications while the modal is open must not be dropped.
      controller.add(_notification('fp-modal-first'));
      await tester.pump();
      expect(reviewed, ['fp-modal-first']);

      // Additional notifications while a review dialog is active are queued
      // and deduplicated by fingerprint.
      controller.add(_notification('fp-modal-first'));
      controller.add(_notification('fp-modal-second'));
      controller.add(_notification('fp-modal-second'));
      controller.add(_notification('fp-modal-third'));
      await tester.pump();
      expect(reviewed, ['fp-modal-first']);

      // Closing the first review drains the next queued item in order.
      completers['fp-modal-first']!.complete();
      await tester.pump();
      expect(reviewed, ['fp-modal-first', 'fp-modal-second']);

      completers['fp-modal-second']!.complete();
      await tester.pump();
      expect(reviewed, ['fp-modal-first', 'fp-modal-second', 'fp-modal-third']);

      completers['fp-modal-third']!.complete();
      await tester.pump();
    },
  );
}
