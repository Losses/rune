import 'package:fluent_ui/fluent_ui.dart';

import '../../../widgets/directional_input/directional_focus.dart';
import '../../l10n.dart';
import '../../router/navigation.dart';

Future<void> showErrorDialog({
  required BuildContext context,
  required String title,
  String? subtitle,
  String? errorMessage,
  String? technicalDetails,
  bool useFilledButton = true,
  bool barrierDismissible = true,
  bool useRootNavigator = true,
}) async {
  final trimmedDetails = technicalDetails?.trim();
  final hasDetails = trimmedDetails != null && trimmedDetails.isNotEmpty;

  await $showModal<bool>(
    context,
    (context, $close) => ContentDialog(
      title: Column(
        children: [
          SizedBox(height: 8),
          Text(title),
        ],
      ),
      constraints: BoxConstraints(
        maxHeight: hasDetails ? 420 : 320,
        maxWidth: 420,
      ),
      content: SingleChildScrollView(
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            if (subtitle != null)
              Text(
                subtitle,
                style: const TextStyle(height: 1.4),
              ),
            if (subtitle != null) const SizedBox(height: 8),
            SelectableText(
              errorMessage ?? S.of(context).unknownError,
            ),
            if (hasDetails) ...[
              const SizedBox(height: 12),
              Expander(
                header: Text(S.of(context).technicalDetails),
                content: SelectableText(
                  trimmedDetails,
                  style: FluentTheme.of(context).typography.caption,
                ),
              ),
            ],
          ],
        ),
      ),
      actions: [
        // The technical details come first in reading order, and Close is
        // what the dialog is answered with.
        DirectionalInitialFocus(
          child: useFilledButton
              ? FilledButton(
                  child: Text(S.of(context).close),
                  onPressed: () => $close(false),
                )
              : Button(
                  child: Text(S.of(context).close),
                  onPressed: () => $close(false),
                ),
        ),
      ],
    ),
    barrierDismissible: barrierDismissible,
    dismissWithEsc: true,
    useRootNavigator: useRootNavigator,
  );
}
