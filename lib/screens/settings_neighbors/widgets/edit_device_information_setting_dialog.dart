import 'package:provider/provider.dart';
import 'package:fluent_ui/fluent_ui.dart';

import '../../../utils/l10n.dart';
import '../../../utils/api/request_failure.dart';
import '../../../utils/dialogs/information/error.dart';
import '../../../widgets/no_shortcuts.dart';
import '../../../widgets/fingerprint/fingerprint_figure.dart';
import '../../../providers/broadcast.dart';

class EditDeviceInformationSettingDialog extends StatefulWidget {
  final void Function(void) $close;

  const EditDeviceInformationSettingDialog({
    super.key,
    required this.$close,
  });

  @override
  EditDeviceInformationSettingDialogState createState() =>
      EditDeviceInformationSettingDialogState();
}

class EditDeviceInformationSettingDialogState
    extends State<EditDeviceInformationSettingDialog> {
  final TextEditingController deviceNameController = TextEditingController();
  bool _saving = false;

  @override
  void initState() {
    final broadcast = Provider.of<BroadcastProvider>(context, listen: false);
    deviceNameController.value =
        TextEditingValue(text: broadcast.deviceAlias ?? "");
    super.initState();
  }

  @override
  void dispose() {
    deviceNameController.dispose();
    super.dispose();
  }

  Future<void> _updateDeviceName() async {
    final nextName = deviceNameController.value.text.trim();
    if (nextName.isEmpty || _saving) return;

    final broadcast = Provider.of<BroadcastProvider>(context, listen: false);
    setState(() => _saving = true);
    try {
      await broadcast.updateDeviceAlias(nextName);
      if (mounted) {
        widget.$close(null);
      }
    } catch (error) {
      if (!mounted) return;
      await showErrorDialog(
        context: context,
        title: S.of(context).unknownError,
        errorMessage: requestErrorText(S.of(context), error),
      );
    } finally {
      if (mounted) {
        setState(() => _saving = false);
      }
    }
  }

  @override
  Widget build(BuildContext context) {
    final s = S.of(context);
    final broadcast = Provider.of<BroadcastProvider>(context);
    final fingerprint = broadcast.fingerprint;

    return NoShortcuts(
      ContentDialog(
        title: Column(
          children: [
            SizedBox(height: 8),
            Text(s.editDeviceInformation),
          ],
        ),
        content: SingleChildScrollView(
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              const SizedBox(height: 16),
              InfoLabel(
                label: s.deviceName,
                child: TextBox(
                  controller: deviceNameController,
                  enabled: !_saving,
                  onChanged: (_) => setState(() {}),
                ),
              ),
              const SizedBox(height: 16),
              InfoLabel(
                label: s.deviceFingerprint,
                child: FingerprintFigure(fingerprint: fingerprint),
              ),
            ],
          ),
        ),
        actions: [
          FilledButton(
            onPressed: _saving || deviceNameController.text.trim().isEmpty
                ? null
                : _updateDeviceName,
            child: Text(s.edit),
          ),
          Button(
            onPressed: _saving ? null : () => widget.$close(null),
            child: Text(s.cancel),
          ),
        ],
      ),
    );
  }
}
