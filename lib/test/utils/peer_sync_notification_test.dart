import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:rune/utils/peer_sync_notification.dart';

void main() {
  test('a runner without the notification channel is not tried again', () {
    expect(
      syncNotificationUpdateRetries(MissingPluginException('no channel')),
      isFalse,
    );
  });

  test('other failures are tried again', () {
    expect(
      syncNotificationUpdateRetries(PlatformException(code: 'denied')),
      isTrue,
    );
    expect(syncNotificationUpdateRetries(StateError('busy')), isTrue);
  });
}
