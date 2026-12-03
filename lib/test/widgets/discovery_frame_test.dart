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
}
