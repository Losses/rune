import 'package:fluent_ui/fluent_ui.dart';

import '../../../utils/l10n.dart';
import '../../../utils/add_library_flows.dart';
import '../../../widgets/settings/settings_action_block.dart';

class SearchRemoteDeviceSettingButton extends StatelessWidget {
  const SearchRemoteDeviceSettingButton({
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
      title: s.searchNeighbors,
      subtitle: s.searchNeighborsSubtitle,
      buttonLabel: s.search,
      onPressed: () => pairRuneDevice(context),
    );
  }
}
