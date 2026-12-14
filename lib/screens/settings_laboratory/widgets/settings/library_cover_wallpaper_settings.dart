import 'package:fluent_ui/fluent_ui.dart';

import '../../../../utils/dialogs/export_cover_wall/show_export_cover_wall_dialog.dart';
import '../../../../widgets/settings/settings_action_block.dart';

class LibraryCoverWallpaperSettings extends StatelessWidget {
  const LibraryCoverWallpaperSettings({super.key});

  @override
  Widget build(BuildContext context) {
    return SettingsActionBlock(
      title: 'Library Cover Wallpaper',
      subtitle:
          'Render a cover wall that includes all tracks. Please be aware that this feature may cause the software to crash due to insufficient available memory.',
      buttonLabel: 'Getting Started',
      filled: true,
      onPressed: () => showExportCoverWallDialog(
        context,
        const [('lib::directory.deep', '/')],
        'Rune',
      ),
    );
  }
}
