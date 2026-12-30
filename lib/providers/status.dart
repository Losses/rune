import 'dart:async';

import 'package:rinf/rinf.dart';
import 'package:flutter/scheduler.dart';
import 'package:fluent_ui/fluent_ui.dart';

import '../utils/playing_item.dart';
import '../widgets/visualizer/engine/tier_frame_pace.dart';
import '../utils/settings_manager.dart';
import '../utils/theme_color_manager.dart';
import '../bindings/bindings.dart';
import '../constants/configurations.dart';

class PlaybackStatusState {
  PlaybackState state;
  bool ready;
  bool buffering;
  double progressSeconds;
  double progressPercentage;
  String? artist;
  String? album;
  String? title;
  double duration;
  int? index;
  String? item;
  PlaybackMode? playbackMode;
  String? coverArtPath;
  String? libPath;

  /// Whether a ready playing or paused track can accept a seek.
  bool get canSeek => ready && state != PlaybackState.stopped;

  PlaybackStatusState({
    this.state = PlaybackState.stopped,
    this.ready = false,
    this.buffering = false,
    this.progressSeconds = 0,
    this.progressPercentage = 0,
    this.artist,
    this.album,
    this.title,
    this.duration = 0,
    this.index,
    this.item,
    this.playbackMode,
    this.coverArtPath,
    this.libPath,
  });

  PlaybackStatusState.from(PlaybackStatusState other)
    : state = other.state,
      ready = other.ready,
      buffering = other.buffering,
      progressSeconds = other.progressSeconds,
      progressPercentage = other.progressPercentage,
      artist = other.artist,
      album = other.album,
      title = other.title,
      duration = other.duration,
      index = other.index,
      item = other.item,
      playbackMode = other.playbackMode,
      coverArtPath = other.coverArtPath,
      libPath = other.libPath;

  // Update from PlaybackStatus (machine generated)
  void updateFrom(PlaybackStatus newStatus) {
    state = newStatus.state;
    ready = newStatus.ready;
    buffering = newStatus.buffering;
    progressSeconds = newStatus.progressSeconds;
    progressPercentage = newStatus.progressPercentage;
    artist = newStatus.artist;
    album = newStatus.album;
    title = newStatus.title;
    duration = newStatus.duration;
    index = newStatus.index;
    item = newStatus.item;
    playbackMode = newStatus.playbackMode;
    coverArtPath = newStatus.coverArtPath;
    libPath = newStatus.libPath;
  }

  @override
  bool operator ==(Object other) {
    if (identical(this, other)) return true;
    if (other is! PlaybackStatusState) return false;

    return state == other.state &&
        ready == other.ready &&
        buffering == other.buffering &&
        progressSeconds == other.progressSeconds &&
        progressPercentage == other.progressPercentage &&
        artist == other.artist &&
        album == other.album &&
        title == other.title &&
        duration == other.duration &&
        index == other.index &&
        item == other.item &&
        playbackMode == other.playbackMode &&
        coverArtPath == other.coverArtPath &&
        libPath == other.libPath;
  }

  @override
  int get hashCode => Object.hash(
    state,
    ready,
    buffering,
    progressSeconds,
    progressPercentage,
    artist,
    album,
    title,
    duration,
    index,
    item,
    playbackMode,
    coverArtPath,
    libPath,
  );
}

class PlaybackStatusProvider with ChangeNotifier, WidgetsBindingObserver {
  final PlaybackStatusState _playbackStatusState = PlaybackStatusState();
  PlayingItem? _playingItem;

  /// Dedicated listenable for 10 Hz playback position updates so progress
  /// widgets update without waking unrelated [PlaybackStatusProvider] listeners.
  final ValueNotifier<({double progressSeconds, double progressPercentage})>
  progressNotifier = ValueNotifier((
    progressSeconds: 0.0,
    progressPercentage: 0.0,
  ));

  PlaybackStatusState get playbackStatus => _playbackStatusState;
  PlayingItem? get playingItem => _playingItem;

  late StreamSubscription<RustSignalPack<PlaybackStatus>> statusSubscription;

  bool _hasPendingNotification = false;
  bool _disposed = false;
  bool _appHidden = false;
  bool _pendingLifecycleNotify = false;
  bool _observerRegistered = false;

  /// A notification of a new playback position, waiting for the tier's next
  /// frame ([_scheduleNotification]).
  Timer? _positionNotification;

  /// The frames the visualizer and the spectrum draw on T0 and T1.
  final TierFramePace _framePace;

  /// What the library of an item declares about its color; available when it
  /// declares nothing.
  final RequestCapability Function(PlayingItem item) _colorCapability;

  static bool _isHiddenLifecycleState(AppLifecycleState? state) {
    return state == AppLifecycleState.paused ||
        state == AppLifecycleState.hidden ||
        state == AppLifecycleState.detached;
  }

  PlaybackStatusProvider({
    Stream<RustSignalPack<PlaybackStatus>>? statusStream,
    RequestCapability Function(PlayingItem item)? colorCapability,
    TierFramePace? framePace,
  }) : _colorCapability =
           colorCapability ?? ((_) => const RequestCapabilityAvailable()),
       _framePace = framePace ?? TierFramePace.shared {
    try {
      final binding = WidgetsBinding.instance;
      binding.addObserver(this);
      _observerRegistered = true;
      _appHidden = _isHiddenLifecycleState(binding.lifecycleState);
    } on AssertionError {
      // Unit tests without a WidgetsBinding do not emit lifecycle events.
    }
    statusSubscription = (statusStream ?? PlaybackStatus.rustSignalStream)
        .listen(_updatePlaybackStatus);
  }

  void _reportUiVisibility(bool visible) {
    try {
      SetUiVisibilityRequest(visible: visible).sendSignalToRust();
    } catch (_) {
      // Unit and widget tests run without an initialized Rust runtime.
    }
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    if (_disposed) return;
    final hidden = _isHiddenLifecycleState(state);
    if (hidden == _appHidden) return;
    _appHidden = hidden;
    _reportUiVisibility(!hidden);
    if (hidden) {
      _positionNotification?.cancel();
      _positionNotification = null;
    } else if (_pendingLifecycleNotify) {
      _pendingLifecycleNotify = false;
      _syncProgressNotifier();
      notifyListeners();
    }
  }

  void _syncProgressNotifier() {
    progressNotifier.value = (
      progressSeconds: _playbackStatusState.progressSeconds,
      progressPercentage: _playbackStatusState.progressPercentage,
    );
  }

  @override
  void dispose() {
    _disposed = true;
    if (_observerRegistered) {
      WidgetsBinding.instance.removeObserver(this);
      _observerRegistered = false;
    }
    _positionNotification?.cancel();
    _positionNotification = null;
    statusSubscription.cancel();
    progressNotifier.dispose();
    super.dispose();
  }

  // Updates that arrive together reach the listeners once, at the start of
  // the next frame. That frame is asked for here: when nothing else draws, a
  // post-frame callback would wait, and the page would show the old status
  // until something else drew.
  //
  // A new position alone, ten times a second while playing, is delivered only
  // through [progressNotifier] so unrelated listeners never wake. When no
  // progress widget is mounted (`!progressNotifier.hasListeners`), zero frames
  // are scheduled. While the visualizer or the spectrum sleeps between the
  // frames it draws on T0 and T1 (TierFramePace), the notification waits and
  // is drawn with their next frame, at most ~33 ms after it arrived at 30 fps.
  void _scheduleNotification({required bool positionOnly}) {
    if (_disposed) return;
    if (_appHidden) {
      _pendingLifecycleNotify = true;
      _positionNotification?.cancel();
      _positionNotification = null;
      return;
    }
    if (positionOnly) {
      if (!progressNotifier.hasListeners) {
        _positionNotification?.cancel();
        _positionNotification = null;
        return;
      }
      final wait = _framePace.untilTickersWake();
      if (wait != null) {
        if (!_hasPendingNotification) {
          _positionNotification ??= Timer(wait, () {
            _positionNotification = null;
            if (_disposed) return;
            _syncProgressNotifier();
          });
        }
        return;
      }
      _positionNotification?.cancel();
      _positionNotification = null;
      _syncProgressNotifier();
      return;
    }
    _positionNotification?.cancel();
    _positionNotification = null;
    if (!_hasPendingNotification) {
      _hasPendingNotification = true;
      SchedulerBinding.instance.scheduleFrameCallback((_) {
        _hasPendingNotification = false;
        if (_disposed) return;
        _syncProgressNotifier();
        notifyListeners();
      });
      // A post-frame callback runs only when a frame happens, and an idle
      // window may not draw one.
      SchedulerBinding.instance.scheduleFrame();
    }
  }

  bool _nonPositionFieldsChanged(
    PlaybackStatus newStatus,
    bool effectiveBuffering,
  ) {
    return _playbackStatusState.state != newStatus.state ||
        _playbackStatusState.ready != newStatus.ready ||
        _playbackStatusState.buffering != effectiveBuffering ||
        _playbackStatusState.artist != newStatus.artist ||
        _playbackStatusState.album != newStatus.album ||
        _playbackStatusState.title != newStatus.title ||
        _playbackStatusState.duration != newStatus.duration ||
        _playbackStatusState.index != newStatus.index ||
        _playbackStatusState.item != newStatus.item ||
        _playbackStatusState.playbackMode != newStatus.playbackMode ||
        _playbackStatusState.coverArtPath != newStatus.coverArtPath ||
        _playbackStatusState.libPath != newStatus.libPath;
  }

  void _updatePlaybackStatus(RustSignalPack<PlaybackStatus> signal) {
    if (_disposed) return;
    final newStatus = signal.message;
    final effectiveBuffering = newStatus.state == PlaybackState.stopped
        ? false
        : newStatus.buffering;
    final nonPositionChanged = _nonPositionFieldsChanged(
      newStatus,
      effectiveBuffering,
    );
    final positionChanged =
        _playbackStatusState.progressSeconds != newStatus.progressSeconds ||
        _playbackStatusState.progressPercentage != newStatus.progressPercentage;

    if (!nonPositionChanged && !positionChanged) return;

    final bool isNewTrack = _playbackStatusState.item != newStatus.item;
    final positionOnly = !nonPositionChanged;

    _playbackStatusState.state = newStatus.state;
    _playbackStatusState.buffering = effectiveBuffering;

    if (newStatus.state != PlaybackState.stopped ||
        _playbackStatusState.libPath != newStatus.libPath) {
      _playbackStatusState.progressSeconds = newStatus.progressSeconds;
      _playbackStatusState.progressPercentage = newStatus.progressPercentage;
      _playbackStatusState.artist = newStatus.artist;
      _playbackStatusState.album = newStatus.album;
      _playbackStatusState.title = newStatus.title;
      _playbackStatusState.duration = newStatus.duration;
      _playbackStatusState.index = newStatus.index;
      _playbackStatusState.item = newStatus.item;
      _playbackStatusState.playbackMode = newStatus.playbackMode;
      _playbackStatusState.ready = newStatus.ready;
      _playbackStatusState.buffering = effectiveBuffering;
      _playbackStatusState.coverArtPath = newStatus.coverArtPath;
      _playbackStatusState.libPath = newStatus.libPath;

      if (isNewTrack || _playingItem == null) {
        final newPlayingItem = newStatus.itemRequest != null
            ? PlayingItem.fromRequest(newStatus.itemRequest!)
            : newStatus.item?.isEmpty == true || newStatus.item == null
            ? null
            : PlayingItem.fromString(newStatus.item!);
        _playingItem = newPlayingItem;
      }

      if (isNewTrack) {
        final newPlayingItem = _playingItem;
        if (newPlayingItem != null) {
          ThemeColorManager().handleCoverArtColorChange(
            newPlayingItem,
            _colorCapability(newPlayingItem),
          );
        }
        if (newStatus.index != null) {
          SettingsManager().setValue(kLastQueueIndexKey, newStatus.index!);
        }
      }
    } else if (newStatus.item == null || newStatus.item!.isEmpty) {
      _playingItem = null;
    }

    _scheduleNotification(positionOnly: positionOnly);
  }

  bool get notReady {
    return _playbackStatusState.ready == false;
  }
}
