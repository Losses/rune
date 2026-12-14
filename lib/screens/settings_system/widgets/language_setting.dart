import 'package:fluent_ui/fluent_ui.dart';

import '../../../config/theme.dart';
import '../../../screens/settings_language/constants/supported_languages.dart';
import '../../../utils/dialogs/settings/show_language_picker_dialog.dart';
import '../../../utils/l10n.dart';
import '../../../widgets/settings/settings_action_block.dart';

class LanguageSettingBlock extends StatelessWidget {
  const LanguageSettingBlock({super.key});

  String _currentLanguageLabel(BuildContext context) {
    final locale = appTheme.locale;
    if (locale == null) {
      return S.of(context).followSystemLanguage;
    }
    for (final language in supportedLanguages) {
      if (language.locale == locale) {
        return language.title;
      }
    }
    return locale.toLanguageTag();
  }

  @override
  Widget build(BuildContext context) {
    return ListenableBuilder(
      listenable: appTheme,
      builder: (context, _) {
        final s = S.of(context);
        return SettingsActionBlock(
          title: s.language,
          subtitle: _currentLanguageLabel(context),
          buttonLabel: s.changeLanguage,
          onPressed: () => showLanguagePickerDialog(context),
        );
      },
    );
  }
}
