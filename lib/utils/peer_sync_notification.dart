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

/// Whether a failed update of the sync notification is worth trying again.
///
/// A [MissingPluginException] means the runner has no notification channel,
/// which no retry changes.
@visibleForTesting
bool syncNotificationUpdateRetries(Object error) =>
    error is! MissingPluginException;

/// Shows one system notification while any remote Rune library syncs in the background.
///
/// Apple TV has no local notifications, so nothing is asked for or shown there.
class PeerSyncNotification with WidgetsBindingObserver {
  /// Begins tracking sync activity, even when the UI is still starting up.
  PeerSyncNotification() {
    // A pass may stop early through cancellation or failure. The worker
    // reports both transitions, including those before the UI is ready.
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
      if (_started) {
        _requestPermissionIfNeeded();
        _update();
      }
    });
  }

  static const _channel = MethodChannel('ci.not.rune/peer_sync_notification');
  // The old flag was also written on Android versions without runtime access.
  static const _askedKey =
      'peer_sync_runtime_notification_permission_requested';
  static const _showDelay = Duration(seconds: 5);
  static const _retryDelay = Duration(seconds: 5);

  late String Function() _title;
  final _clock = Stopwatch()..start();
  final _activeLibraries = <String, Duration>{};
  late final StreamSubscription<RustSignalPack<PeerMetadataSyncActivityChanged>>
  _subscription;
  AppLifecycleState? _lifecycle;
  bool _hasSeenSync = false;
  bool _permissionRequested = false;
  bool _started = false;
  bool _disposed = false;
  Future<void>? _permissionRequest;

  // A null publication state needs reconciliation after a partial failure.
  bool _shouldShow = false;
  bool? _published = false;
  bool _publishing = false;
  Timer? _transition;
  Timer? _retry;
  LocalNotification? _desktopNotification;

  /// Starts posting once the app is ready, using [title] for localized text.
  void start({required String Function() title}) {
    if (_disposed) return;
    _title = title;
    if (_started) return;
    _started = true;
    final binding = WidgetsBinding.instance;
    _lifecycle = binding.lifecycleState;
    binding.addObserver(this);
    _requestPermissionIfNeeded();
    _update();
  }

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

  static bool get _hasMobileNotifications =>
      Platform.isAndroid || (Platform.isIOS && !isTvOS);

  void _requestPermissionIfNeeded() {
    if (!_hasMobileNotifications ||
        _permissionRequested ||
        _permissionRequest != null ||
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
        if (await requestAndroidNotificationPermission()) {
          await settings.setValue(_askedKey, true);
        }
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
      if (_shouldShow) _setVisibility(false);
      return;
    }

    if (_activeLibraries.isEmpty) {
      // Only keep a successfully posted notice through short gaps.
      if (_shouldShow && _published == true) {
        _transition = Timer(
          const Duration(seconds: 1),
          () => _setVisibility(false),
        );
      } else if (_shouldShow) {
        _setVisibility(false);
      }
      return;
    }
    if (_shouldShow && _published == true) return;

    // The first active entry is the oldest. Count from its start even if
    // the app was in the foreground at the time.
    final elapsed = _clock.elapsed - _activeLibraries.values.first;
    final remaining = _showDelay - elapsed;
    if (remaining <= Duration.zero) {
      if (_shouldShow) {
        unawaited(_publish());
      } else {
        _setVisibility(true);
      }
    } else {
      if (_shouldShow) _setVisibility(false);
      _transition = Timer(remaining, _update);
    }
  }

  void _setVisibility(bool visible) {
    _shouldShow = visible;
    _retry?.cancel();
    _retry = null;
    unawaited(_publish());
  }

  Future<void> _publish() async {
    if (_publishing || _published == _shouldShow || _retry != null) return;
    final visible = _shouldShow;
    _publishing = true;
    try {
      final permissionRequest = _permissionRequest;
      if (visible && permissionRequest != null) await permissionRequest;
      if (_shouldShow != visible || (visible && _activeLibraries.isEmpty)) {
        return;
      }

      // If the platform call throws, a hide must still reach the platform
      // because the failed show may already have posted the notification.
      _published = null;
      _published = await _updatePlatformNotification(visible);
    } on Object catch (error) {
      warn$('Could not update the sync notification: $error');
      if (_shouldShow == visible &&
          !_disposed &&
          syncNotificationUpdateRetries(error)) {
        _retry = Timer(_retryDelay, () {
          _retry = null;
          unawaited(_publish());
        });
      }
    } finally {
      _publishing = false;
      if (_shouldShow != visible) unawaited(_publish());
    }
  }

  Future<bool> _updatePlatformNotification(bool visible) async {
    if (isDesktop) {
      await _updateDesktopNotification(visible);
      return visible;
    }
    if (!_hasMobileNotifications) return false;
    if (visible) {
      return await _channel.invokeMethod<bool>('show', _title()) ?? false;
    }
    await _channel.invokeMethod<void>('hide');
    return false;
  }

  Future<void> _updateDesktopNotification(bool visible) async {
    if (visible) {
      final notification = _desktopNotification ??= LocalNotification(
        identifier: 'rune.peer_library_sync',
        title: _title(),
        silent: true,
      );
      await notification.show();
    } else if (_desktopNotification case final notification?) {
      await notification.destroy();
      _desktopNotification = null;
    }
  }

  /// Stops listening and clears the active notification.
  void dispose() {
    _disposed = true;
    WidgetsBinding.instance.removeObserver(this);
    unawaited(_subscription.cancel());
    _transition?.cancel();
    _setVisibility(false);
  }
}
