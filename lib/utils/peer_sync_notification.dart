import 'dart:async';
import 'dart:io';

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:local_notifier/local_notifier.dart';
import 'package:rinf/rinf.dart';

import '../bindings/bindings.dart';
import 'android_media_permission.dart';
import 'platform.dart';
import 'rune_log.dart';
import 'settings_manager.dart';

/// Shows one system notification while any remote Rune library syncs in the background.
class PeerSyncNotification with WidgetsBindingObserver {
  PeerSyncNotification({required this.title}) {
    final binding = WidgetsBinding.instance;
    _lifecycle = binding.lifecycleState;
    binding.addObserver(this);

    // A pass may stop early through cancellation or failure. The worker
    // reports both transitions independently of the library settings UI.
    _subscription = PeerMetadataSyncActivityChanged.rustSignalStream.listen((
      signal,
    ) {
      final activity = signal.message;
      if (activity.active) {
        _hasSeenSync = true;
        _activeLibraries.putIfAbsent(activity.libraryId, () => _clock.elapsed);
      } else {
        _activeLibraries.remove(activity.libraryId);
      }
      _requestPermissionIfNeeded();
      _update();
    });
  }

  static const _channel = MethodChannel('ci.not.rune/peer_sync_notification');
  static const _askedKey = 'peer_sync_notification_permission_requested';
  static const _showDelay = Duration(seconds: 5);
  final String Function() title;
  final _clock = Stopwatch()..start();
  final _activeLibraries = <String, Duration>{};
  late final StreamSubscription<RustSignalPack<PeerMetadataSyncActivityChanged>>
  _subscription;
  AppLifecycleState? _lifecycle;
  bool _hasSeenSync = false;
  bool _permissionRequested = false;
  bool _visible = false;
  bool _disposed = false;
  Timer? _transition;
  Future<void>? _permissionRequest;
  Future<void> _notificationUpdate = Future.value();
  LocalNotification? _desktopNotification;

  bool get _inBackground => switch (_lifecycle) {
    AppLifecycleState.hidden || AppLifecycleState.paused => true,
    AppLifecycleState.inactive => isDesktop,
    _ => false,
  };

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    _lifecycle = state;
    _requestPermissionIfNeeded();
    _update();
  }

  void _requestPermissionIfNeeded() {
    if (!(Platform.isAndroid || Platform.isIOS) ||
        _permissionRequested ||
        !_hasSeenSync ||
        _lifecycle != AppLifecycleState.resumed) {
      return;
    }
    _permissionRequested = true;
    _permissionRequest = _requestPermission().whenComplete(() {
      _permissionRequest = null;
    });
  }

  Future<void> _requestPermission() async {
    try {
      if (Platform.isAndroid) {
        final settings = SettingsManager();
        if (await settings.getValue<bool>(_askedKey) == true) return;
        if (_disposed || _lifecycle != AppLifecycleState.resumed) {
          _permissionRequested = false;
          return;
        }
        await requestAndroidNotificationPermission();
        await settings.setValue(_askedKey, true);
      } else {
        await _channel.invokeMethod<void>('requestPermission');
      }
    } on Object catch (error) {
      _permissionRequested = false;
      warn$('Could not request sync notification permission: $error');
    }
  }

  void _update() {
    _transition?.cancel();
    _transition = null;
    if (!_inBackground) {
      if (_visible) _publish(false);
      return;
    }

    // Keep a shown notification through short gaps between sync passes.
    if (_visible) {
      if (_activeLibraries.isEmpty) {
        _transition = Timer(const Duration(seconds: 1), () => _publish(false));
      }
      return;
    }

    // The first active entry is the oldest. Count from its start even if
    // the app was in the foreground at the time.
    if (_activeLibraries.isEmpty) return;
    final elapsed = _clock.elapsed - _activeLibraries.values.first;
    final remaining = _showDelay - elapsed;
    if (remaining <= Duration.zero) {
      _publish(true);
    } else {
      _transition = Timer(remaining, _update);
    }
  }

  void _publish(bool visible) {
    _visible = visible;
    _notificationUpdate = _notificationUpdate
        .then((_) async {
          final permissionRequest = _permissionRequest;
          if (visible && permissionRequest != null) await permissionRequest;
          if (_visible != visible) return;
          if (isDesktop) {
            await _updateDesktopNotification(visible);
          } else if (Platform.isAndroid || Platform.isIOS) {
            await _channel.invokeMethod<void>(
              visible ? 'show' : 'hide',
              visible ? title() : null,
            );
          }
        })
        .catchError((Object error) {
          warn$('Could not update the sync notification: $error');
        });
  }

  Future<void> _updateDesktopNotification(bool visible) async {
    if (visible) {
      final notification = _desktopNotification ??= LocalNotification(
        identifier: 'rune.peer_library_sync',
        title: title(),
        silent: true,
      );
      await notification.show();
    } else if (_desktopNotification case final notification?) {
      _desktopNotification = null;
      await notification.destroy();
    }
  }

  /// Stops listening and clears the active notification.
  void dispose() {
    _disposed = true;
    WidgetsBinding.instance.removeObserver(this);
    unawaited(_subscription.cancel());
    _transition?.cancel();
    if (_visible) _publish(false);
  }
}
