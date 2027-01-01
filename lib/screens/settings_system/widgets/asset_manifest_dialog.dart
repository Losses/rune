import 'package:fluent_ui/fluent_ui.dart';

import '../../../bindings/bindings.dart';
import '../../../utils/l10n.dart';
import '../../../utils/router/navigation.dart';
import '../../../widgets/no_shortcuts.dart';

/// Result returned by [showAssetManifestDialog].
///
/// A `null` return value means the user cancelled the dialog.
class AssetManifestDialogResult {
  const AssetManifestDialogResult({required this.sourceMode, this.url});

  /// Selected manifest catalog mode.
  final AssetManifestSourceMode sourceMode;

  /// Trimmed custom manifest URL when [sourceMode] is [AssetManifestSourceMode.custom].
  final String? url;
}

/// Opens a Fluent dialog allowing the user to select the default catalog,
/// configure a custom HTTPS catalog URL, or disable offline downloads.
Future<AssetManifestDialogResult?> showAssetManifestDialog(
  BuildContext context, {
  AssetManifestSourceMode initialSourceMode =
      AssetManifestSourceMode.defaultSource,
  String? initialUrl,
}) {
  return $showModal<AssetManifestDialogResult>(
    context,
    (context, close) => _AssetManifestDialog(
      initialSourceMode: initialSourceMode,
      initialUrl: initialUrl,
      onClose: close,
    ),
    barrierDismissible: true,
    dismissWithEsc: true,
  );
}

class _AssetManifestDialog extends StatefulWidget {
  const _AssetManifestDialog({
    required this.initialSourceMode,
    required this.initialUrl,
    required this.onClose,
  });

  final AssetManifestSourceMode initialSourceMode;
  final String? initialUrl;
  final void Function(AssetManifestDialogResult?) onClose;

  @override
  State<_AssetManifestDialog> createState() => _AssetManifestDialogState();
}

class _AssetManifestDialogState extends State<_AssetManifestDialog> {
  late final TextEditingController _controller;

  @override
  void initState() {
    super.initState();
    final seed = widget.initialSourceMode == AssetManifestSourceMode.custom
        ? (widget.initialUrl ?? '')
        : '';
    _controller = TextEditingController(text: seed);
  }

  @override
  void dispose() {
    _controller.dispose();
    super.dispose();
  }

  void _save() {
    final trimmed = _controller.text.trim();
    if (trimmed.isEmpty) {
      // Preserve Disabled when saving an empty box without explicitly switching modes.
      widget.onClose(
        AssetManifestDialogResult(
          sourceMode: widget.initialSourceMode == AssetManifestSourceMode.custom
              ? AssetManifestSourceMode.defaultSource
              : widget.initialSourceMode,
        ),
      );
      return;
    }
    widget.onClose(
      AssetManifestDialogResult(
        sourceMode: AssetManifestSourceMode.custom,
        url: trimmed,
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final s = S.of(context);
    final typography = FluentTheme.of(context).typography;

    return NoShortcuts(
      ContentDialog(
        constraints: const BoxConstraints(maxWidth: 480),
        title: Text(s.offlineDataDialogTitle),
        content: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Text(
              s.offlineDataDialogSubtitle,
              style: typography.body?.copyWith(height: 1.4),
            ),
            const SizedBox(height: 12),
            TextBox(
              controller: _controller,
              placeholder: s.offlineDataDialogPlaceholder,
              autofocus: true,
              onSubmitted: (_) => _save(),
            ),
            const SizedBox(height: 12),
            Wrap(
              spacing: 8,
              runSpacing: 8,
              children: [
                Button(
                  onPressed: () => widget.onClose(
                    const AssetManifestDialogResult(
                      sourceMode: AssetManifestSourceMode.defaultSource,
                    ),
                  ),
                  child: Text(s.offlineDataUseDefault),
                ),
                Button(
                  onPressed: () => widget.onClose(
                    const AssetManifestDialogResult(
                      sourceMode: AssetManifestSourceMode.disabled,
                    ),
                  ),
                  child: Text(s.offlineDataDisable),
                ),
              ],
            ),
          ],
        ),
        actions: [
          Button(onPressed: () => widget.onClose(null), child: Text(s.cancel)),
          FilledButton(onPressed: _save, child: Text(s.save)),
        ],
      ),
    );
  }
}
