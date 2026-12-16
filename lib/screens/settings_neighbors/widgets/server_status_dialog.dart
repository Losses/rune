import 'dart:async';

import 'package:fluent_ui/fluent_ui.dart';

import '../../../utils/l10n.dart';
import '../../../utils/api/check_device_on_server.dart';
import '../../../utils/api/request_failure.dart';
import '../../../utils/dialogs/information/error.dart';
import '../../../bindings/bindings.dart';

/// Asks the server whether it has approved this device.
typedef DeviceStatusCheck = Future<CheckDeviceOnServerResponse> Function(
  List<String> hosts,
  String fingerprint,
);

class ServerStatusDialog extends StatefulWidget {
  final List<String> hosts;
  final String fingerprint;
  final Function(CheckDeviceOnServerResponse?) close;

  /// Polls the server for its decision; defaults to the real request.
  final DeviceStatusCheck check;

  const ServerStatusDialog({
    super.key,
    required this.hosts,
    required this.fingerprint,
    required this.close,
    this.check = checkDeviceOnServer,
  });

  @override
  ServerStatusDialogState createState() => ServerStatusDialogState();
}

class ServerStatusDialogState extends State<ServerStatusDialog> {
  StreamSubscription? _pollingSubscription;

  @override
  void initState() {
    super.initState();
    _startPolling();
  }

  @override
  void dispose() {
    _pollingSubscription?.cancel();
    super.dispose();
  }

  void _startPolling() {
    _pollingSubscription = Stream.periodic(const Duration(seconds: 2))
        .asyncMap((_) => _checkDeviceStatus())
        .listen(
      (response) {
        if (!mounted) return;
        if (response.status != ClientStatus.pending) {
          widget.close(response);
        }
      },
      onError: (e) async {
        await _handlePollingError(e);
      },
    );
  }

  Future<CheckDeviceOnServerResponse> _checkDeviceStatus() async {
    return await widget.check(widget.hosts, widget.fingerprint);
  }

  Future<void> _handlePollingError(Object error) async {
    if (!mounted) return;
    _pollingSubscription?.cancel();
    widget.close(null);
    await showErrorDialog(
      context: context,
      title: S.of(context).unknownError,
      errorMessage: requestErrorText(S.of(context), error),
    );
  }

  void _cancelPolling() {
    _pollingSubscription?.cancel();
    widget.close(null);
  }

  @override
  Widget build(BuildContext context) {
    return ContentDialog(
      constraints: const BoxConstraints(maxWidth: 400),
      content: Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          const Center(child: ProgressRing()),
          const SizedBox(height: 20),
          Text(
            S.of(context).waitForApprove,
            textAlign: TextAlign.center,
          ),
        ],
      ),
      actions: [
        Button(
          onPressed: _cancelPolling,
          child: Text(S.of(context).cancel),
        ),
      ],
    );
  }
}
