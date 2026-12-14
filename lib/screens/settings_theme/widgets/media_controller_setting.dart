import 'package:fluent_ui/fluent_ui.dart';

import '../../../utils/dialogs/settings/show_media_controller_dialog.dart';
import '../../../utils/l10n.dart';
import '../../../widgets/settings/settings_action_block.dart';

class MediaControllerSettingBlock extends StatelessWidget {
  const MediaControllerSettingBlock({super.key});

  @override
  Widget build(BuildContext context) {
    final s = S.of(context);
    return SettingsActionBlock(
      title: s.controller,
      subtitle: s.controllerSubtitle,
      buttonLabel: s.customize,
      onPressed: () => showMediaControllerDialog(context),
    );
  }
}
