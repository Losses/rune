import 'dart:async';

import 'package:flutter/widgets.dart';
import 'package:rinf/rinf.dart';

import '../../screens/settings_server/utils/show_review_connection_dialog.dart';

import '../../bindings/bindings.dart';

class DiscoveryFrame extends StatefulWidget {
  const DiscoveryFrame(
    this.child, {
    super.key,
    this.notifications,
    this.onReview,
  });

  final Widget child;
  final Stream<RustSignalPack<IncommingClientPermissionNotification>>?
  notifications;
  final void Function(BuildContext context, ClientSummary client)? onReview;

  @override
  DiscoveryFrameState createState() => DiscoveryFrameState();
}

final _lastHandledMap = <String, DateTime>{};

class DiscoveryFrameState extends State<DiscoveryFrame> {
  StreamSubscription<RustSignalPack<IncommingClientPermissionNotification>>?
  _subscription;

  @override
  void initState() {
    super.initState();

    final stream =
        widget.notifications ??
        IncommingClientPermissionNotification.rustSignalStream;
    _subscription = stream.listen((data) {
      if (!mounted) return;
      if (ModalRoute.of(context)?.isCurrent != true) return;

      final client = data.message.user;
      final fingerprint = client.fingerprint;
      final review = widget.onReview ?? showReviewConnectionDialog;

      if (fingerprint.isEmpty) {
        review(context, client);
        return;
      }

      final now = DateTime.now();
      final lastHandledTime = _lastHandledMap[fingerprint];

      if (lastHandledTime == null ||
          now.difference(lastHandledTime).inSeconds >= 5) {
        _lastHandledMap[fingerprint] = now;
        review(context, client);
      }
    });
  }

  @override
  void dispose() {
    _subscription?.cancel();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    return widget.child;
  }
}
