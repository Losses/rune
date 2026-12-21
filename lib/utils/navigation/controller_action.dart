import 'package:fluent_ui/fluent_ui.dart';

import '../../bindings/bindings.dart';
import '../../utils/navigation/controller_intent.dart';
import '../../utils/router/history.dart';

class ControllerAction extends Action<ControllerIntent> {
  static const Set<String> _modalBlockedIds = {
    'playlist',
    'play_on',
    'cover_wall',
    'lyric',
    'visualizer_lab',
  };

  final BuildContext context;

  ControllerAction(this.context);

  bool _isBlockedByModal(ControllerIntent intent) =>
      _modalBlockedIds.contains(intent.entry.id) && $history.hasModal;

  // A control the current target hides or disables takes no shortcut either,
  // and its key goes on to whatever else takes it.
  @override
  bool isEnabled(covariant ControllerIntent intent) {
    if (_isBlockedByModal(intent)) {
      return false;
    }

    return intent.entry.capability(context, false) is RequestCapabilityAvailable;
  }

  @override
  void invoke(covariant ControllerIntent intent) {
    if (_isBlockedByModal(intent)) {
      return;
    }

    final fn = intent.entry.onShortcut;

    if (fn != null) {
      fn(context);
    }
  }
}
