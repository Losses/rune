import 'package:fluent_ui/fluent_ui.dart';

import '../../../utils/l10n.dart';
import '../../../widgets/settings/settings_action_block.dart';
import '../utils/show_edit_device_information_setting_dialog.dart';

class EditDeviceInformationSettingButton extends StatelessWidget {
  const EditDeviceInformationSettingButton({super.key});

  @override
  Widget build(BuildContext context) {
    final s = S.of(context);
    return SettingsActionBlock(
      title: s.editDeviceInformation,
      subtitle: s.editDeviceInformationSubtitle,
      buttonLabel: s.edit,
      onPressed: () => showEditDeviceInformationSettingDialog(context),
    );
  }
}
