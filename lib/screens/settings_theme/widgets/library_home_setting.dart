import 'package:fluent_ui/fluent_ui.dart';

import '../../../utils/dialogs/settings/show_library_home_dialog.dart';
import '../../../utils/l10n.dart';
import '../../../widgets/settings/settings_action_block.dart';

class LibraryHomeSettingBlock extends StatelessWidget {
  const LibraryHomeSettingBlock({super.key});

  @override
  Widget build(BuildContext context) {
    final s = S.of(context);
    return SettingsActionBlock(
      title: s.home,
      subtitle: s.libraryHomeSubtitle,
      buttonLabel: s.customize,
      onPressed: () => showLibraryHomeDialog(context),
    );
  }
}
