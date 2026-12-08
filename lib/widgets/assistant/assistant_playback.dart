import 'package:flutter/foundation.dart';

import '../../bindings/bindings.dart' show PlaybackMode;
import 'assistant_ipc.dart';

/// The playback state the assistant's media bubble reads.
///
/// In the assistant process it mirrors the snapshots the main process
/// forwards over IPC and never calls the Rust hub: the transport controls and
/// the heart write through the injected callbacks, which forward to the main
/// process. The cover path in a snapshot is already a local file.
class AssistantPlaybackModel extends ChangeNotifier {
  AssistantPlaybackSnapshot _snapshot = const AssistantPlaybackSnapshot();

  /// The latest snapshot the main process sent.
  AssistantPlaybackSnapshot get snapshot => _snapshot;

  /// Toggle play/pause through the main process.
  final VoidCallback? onPlayPause;

  /// Skip to the previous track through the main process.
  final VoidCallback? onPrevious;

  /// Skip to the next track through the main process.
  final VoidCallback? onNext;

  /// Switch the playback mode through the main process.
  final void Function(PlaybackMode mode)? onMode;

  /// Write the playing track's like state through the main process.
  final void Function(bool liked)? onToggleLiked;

  AssistantPlaybackModel({
    this.onPlayPause,
    this.onPrevious,
    this.onNext,
    this.onMode,
    this.onToggleLiked,
  });

  /// Apply a snapshot from the main process.
  void update(AssistantPlaybackSnapshot snapshot) {
    _snapshot = snapshot;
    notifyListeners();
  }

  /// Whether the heart can be pressed: a known, likeable track.
  bool get canLike => _snapshot.trackKey != null && _snapshot.isLiked != null;

  /// Ask the main process to flip the like state.
  void toggleLiked() {
    final liked = _snapshot.isLiked;
    if (liked == null) return;
    onToggleLiked?.call(!liked);
  }
}