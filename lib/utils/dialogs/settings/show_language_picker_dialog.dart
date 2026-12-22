import 'package:fluent_ui/fluent_ui.dart';
import 'package:material_symbols_icons/symbols.dart';

import '../../../config/theme.dart';
import '../../../constants/configurations.dart';
import '../../../screens/settings_language/constants/supported_languages.dart';
import '../../../utils/l10n.dart';
import '../../../utils/locale.dart';
import '../../../utils/router/navigation.dart';
import '../../../utils/settings_manager.dart';

final _settingsManager = SettingsManager();

Future<void> showLanguagePickerDialog(BuildContext context) async {
  await $showModal<void>(
    context,
    (context, close) => _LanguagePickerDialog(onClose: () => close(null)),
    contentScrolls: true,
    barrierDismissible: true,
    dismissWithEsc: true,
  );
}

class _LanguagePickerDialog extends StatefulWidget {
  const _LanguagePickerDialog({required this.onClose});

  final VoidCallback onClose;

  @override
  State<_LanguagePickerDialog> createState() => _LanguagePickerDialogState();
}

class _LanguagePickerDialogState extends State<_LanguagePickerDialog> {
  Locale? _selectedLocale;

  @override
  void initState() {
    super.initState();
    _selectedLocale = appTheme.locale;
    _loadLocale();
  }

  Future<void> _loadLocale() async {
    final storedLocale = await _settingsManager.getValue<String>(kLocaleKey);
    if (!mounted) return;
    setState(() {
      _selectedLocale = localeFromString(storedLocale);
    });
  }

  Future<void> _updateLocale(Locale? newLocale) async {
    if (!mounted) return;
    setState(() {
      _selectedLocale = newLocale;
    });
    appTheme.locale = newLocale;

    if (newLocale != null) {
      final parts = <String>[newLocale.languageCode];
      if (newLocale.scriptCode != null) {
        parts.add('s_${newLocale.scriptCode}');
      }
      if (newLocale.countryCode != null) {
        parts.add('c_${newLocale.countryCode}');
      }
      await _settingsManager.setValue(kLocaleKey, parts.join('|'));
    } else {
      await _settingsManager.removeValue(kLocaleKey);
    }
  }

  @override
  Widget build(BuildContext context) {
    final s = S.of(context);
    final theme = FluentTheme.of(context);
    final selectedBg = theme.accentColor
        .defaultBrushFor(theme.brightness)
        .withValues(alpha: 0.12);

    return ContentDialog(
      title: Text(s.language),
      content: ConstrainedBox(
        constraints: const BoxConstraints(maxHeight: 420),
        child: SizedBox(
          width: double.maxFinite,
          child: ListView(
            shrinkWrap: true,
            children: [
              _LanguageOptionTile(
                title: s.followSystemLanguage,
                subtitle: s.followSystemLanguageSubtitle,
                selected: _selectedLocale == null,
                selectedBackground: selectedBg,
                onSelect: () => _updateLocale(null),
              ),
              for (final language in supportedLanguages)
                _LanguageOptionTile(
                  title: language.title,
                  subtitle: language.sampleText,
                  experimental: language.experimental,
                  selected: _selectedLocale == language.locale,
                  selectedBackground: selectedBg,
                  onSelect: () => _updateLocale(language.locale),
                ),
            ],
          ),
        ),
      ),
      actions: [
        Button(
          onPressed: widget.onClose,
          child: Text(s.close),
        ),
      ],
    );
  }
}

class _LanguageOptionTile extends StatelessWidget {
  const _LanguageOptionTile({
    required this.title,
    required this.subtitle,
    required this.selected,
    required this.selectedBackground,
    required this.onSelect,
    this.experimental = false,
  });

  final String title;
  final String subtitle;
  final bool selected;
  final Color selectedBackground;
  final VoidCallback onSelect;
  final bool experimental;

  @override
  Widget build(BuildContext context) {
    final theme = FluentTheme.of(context);

    return Padding(
      padding: const EdgeInsets.symmetric(vertical: 2),
      child: GestureDetector(
        behavior: HitTestBehavior.opaque,
        onTap: onSelect,
        child: Container(
          padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 8),
          decoration: BoxDecoration(
            color: selected ? selectedBackground : Colors.transparent,
            borderRadius: BorderRadius.circular(4),
          ),
          child: Row(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Padding(
                padding: const EdgeInsets.only(top: 2),
                child: RadioButton(
                  checked: selected,
                  onChanged: (checked) {
                    if (checked) onSelect();
                  },
                ),
              ),
              const SizedBox(width: 10),
              Expanded(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Row(
                      children: [
                        Flexible(
                          child: Text(
                            title,
                            style: theme.typography.body?.copyWith(
                              fontWeight: selected
                                  ? FontWeight.w600
                                  : FontWeight.normal,
                            ),
                          ),
                        ),
                        if (experimental) ...[
                          const SizedBox(width: 6),
                          Icon(
                            Symbols.experiment,
                            size: 14,
                            color: theme.resources.textFillColorSecondary,
                          ),
                        ],
                      ],
                    ),
                    const SizedBox(height: 2),
                    Text(
                      subtitle,
                      maxLines: 2,
                      overflow: TextOverflow.ellipsis,
                      style: theme.typography.caption?.copyWith(
                        color: theme.resources.textFillColorSecondary,
                      ),
                    ),
                  ],
                ),
              ),
            ],
          ),
        ),
      ),
    );
  }
}
