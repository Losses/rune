import 'package:fluent_ui/fluent_ui.dart';

class SettingsBlockTitle extends StatelessWidget {
  const SettingsBlockTitle({
    super.key,
    required this.title,
    required this.subtitle,
  });

  final String title;
  final String subtitle;

  @override
  Widget build(BuildContext context) {
    final theme = FluentTheme.of(context);

    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      mainAxisSize: MainAxisSize.min,
      children: [
        Text(
          title,
          style: theme.typography.body?.apply(fontSizeFactor: 1.1),
          softWrap: true,
          textAlign: TextAlign.start,
        ),
        if (subtitle.isNotEmpty) ...[
          const SizedBox(height: 4),
          Text(
            subtitle,
            style: theme.typography.caption?.copyWith(
              color: theme.resources.textFillColorSecondary,
              height: 1.35,
            ),
            softWrap: true,
            textAlign: TextAlign.start,
          ),
        ],
      ],
    );
  }
}
