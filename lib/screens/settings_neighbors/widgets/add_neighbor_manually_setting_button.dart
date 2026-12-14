import 'package:fluent_ui/fluent_ui.dart';

import '../../../utils/l10n.dart';
import '../../../widgets/settings/settings_action_block.dart';

import '../utils/show_add_remote_device_dialog.dart';

class AddNeighborManuallySettingButton extends StatelessWidget {
  const AddNeighborManuallySettingButton({
    super.key,
    required this.tryClose,
    required this.navigateIfFailed,
  });

  final bool tryClose;
  final bool navigateIfFailed;

  @override
  Widget build(BuildContext context) {
    final s = S.of(context);
    return SettingsActionBlock(
      title: s.addNeighborManually,
      subtitle: s.addNeighborManuallySubtitle,
      buttonLabel: s.addNeighborManually,
      onPressed: () => showAddRemoteDeviceDialog(navigateIfFailed, context),
    );
  }
}
