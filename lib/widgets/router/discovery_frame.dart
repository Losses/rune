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
  final FutureOr<void> Function(BuildContext context, ClientSummary client)?
  onReview;

  @override
  DiscoveryFrameState createState() => DiscoveryFrameState();
}

final _lastHandledMap = <String, DateTime>{};

class DiscoveryFrameState extends State<DiscoveryFrame> {
  static final List<DiscoveryFrameState> _mountedFrames = [];

  StreamSubscription<RustSignalPack<IncommingClientPermissionNotification>>?
  _subscription;
  final List<ClientSummary> _pendingQueue = [];
  bool _isReviewing = false;
  String? _activeFingerprint;

  @override
  void initState() {
    super.initState();
    _mountedFrames.add(this);

    final stream =
        widget.notifications ??
        IncommingClientPermissionNotification.rustSignalStream;
    _subscription = stream.listen(_handleNotification);
  }

  bool _isActiveFrame() {
    if (!mounted) return false;
    if (ModalRoute.of(context)?.isCurrent == true) return true;

    for (final frame in _mountedFrames) {
      if (frame != this &&
          frame.mounted &&
          ModalRoute.of(frame.context)?.isCurrent == true) {
        return false;
      }
    }

    // No DiscoveryFrame is on the current route (for example, a root modal
    // dialog is open above the active page). Let the topmost mounted frame
    // handle and queue incoming pairing requests instead of dropping them.
    return _mountedFrames.isNotEmpty && _mountedFrames.last == this;
  }

  void _handleNotification(
    RustSignalPack<IncommingClientPermissionNotification> data,
  ) {
    if (!_isActiveFrame()) return;

    final client = data.message.user;
    final fingerprint = client.fingerprint;

    if (fingerprint.isNotEmpty) {
      if (_activeFingerprint == fingerprint ||
          _pendingQueue.any((item) => item.fingerprint == fingerprint)) {
        return;
      }

      final now = DateTime.now();
      final lastHandledTime = _lastHandledMap[fingerprint];
      if (lastHandledTime != null &&
          now.difference(lastHandledTime).inSeconds < 5) {
        return;
      }
    }

    _pendingQueue.add(client);
    unawaited(_drainQueue());
  }

  Future<void> _drainQueue() async {
    if (_isReviewing || !mounted || _pendingQueue.isEmpty) return;

    _isReviewing = true;
    try {
      while (mounted && _pendingQueue.isNotEmpty) {
        final client = _pendingQueue.removeAt(0);
        final fingerprint = client.fingerprint;
        if (fingerprint.isNotEmpty) {
          _lastHandledMap[fingerprint] = DateTime.now();
          _activeFingerprint = fingerprint;
        } else {
          _activeFingerprint = null;
        }

        final review = widget.onReview ?? showReviewConnectionDialog;
        try {
          await review(context, client);
        } finally {
          _activeFingerprint = null;
        }
      }
    } finally {
      _isReviewing = false;
    }
  }

  @override
  void dispose() {
    _mountedFrames.remove(this);
    _pendingQueue.clear();
    _subscription?.cancel();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    return widget.child;
  }
}
