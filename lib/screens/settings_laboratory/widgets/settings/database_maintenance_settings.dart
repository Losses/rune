import 'package:fluent_ui/fluent_ui.dart';

import '../../../../utils/api/compact_library_database.dart';
import '../../../../utils/api/request_failure.dart';
import '../../../../utils/dialogs/information/error.dart';
import '../../../../utils/dialogs/information/information.dart';
import '../../../../utils/l10n.dart';
import '../settings_card.dart';

typedef DatabaseMaintenanceRunner =
    Future<DatabaseMaintenanceResult> Function();

class DatabaseMaintenanceSettings extends StatefulWidget {
  const DatabaseMaintenanceSettings({
    super.key,
    this.run = compactLibraryDatabase,
  });

  /// Runs the maintenance pass; defaults to the real request to the Rust
  /// backend.
  final DatabaseMaintenanceRunner run;

  @override
  State<DatabaseMaintenanceSettings> createState() =>
      _DatabaseMaintenanceSettingsState();
}

class _DatabaseMaintenanceSettingsState
    extends State<DatabaseMaintenanceSettings> {
  bool _running = false;

  Future<void> _run() async {
    setState(() => _running = true);
    DatabaseMaintenanceResult? result;
    Object? failure;
    try {
      result = await widget.run();
    } catch (error) {
      failure = error;
    }
    if (!mounted) return;
    setState(() => _running = false);
    final s = S.of(context);
    if (failure != null) {
      await showErrorDialog(
        context: context,
        title: s.databaseMaintenance,
        errorMessage: requestErrorText(s, failure),
      );
      return;
    }
    final completed = result!;
    await showInformationDialog(
      context: context,
      title: s.databaseMaintenance,
      subtitle:
          '${s.databaseMaintenanceResult(
            completed.coversNormalized,
            completed.provenanceSlimmed,
            _formatBytes(completed.bytesBefore),
            _formatBytes(completed.bytesAfter),
          )}\n'
          '${completed.vacuumed ? s.databaseMaintenanceVacuumed : s.databaseMaintenanceVacuumSkipped}',
    );
  }

  @override
  Widget build(BuildContext context) {
    final s = S.of(context);
    return SettingsCard(
      title: s.databaseMaintenance,
      description: s.databaseMaintenanceDescription,
      content: _running
          ? Row(
              children: [
                const ProgressRing(),
                const SizedBox(width: 12),
                Text(s.databaseMaintenanceRunning),
              ],
            )
          : Button(
              onPressed: _run,
              child: Text(s.databaseMaintenanceRun),
            ),
    );
  }
}

String _formatBytes(int bytes) {
  const kib = 1024;
  const mib = kib * 1024;
  const gib = mib * 1024;
  if (bytes < kib) return '$bytes B';
  if (bytes < mib) return '${(bytes / kib).toStringAsFixed(1)} KiB';
  if (bytes < gib) return '${(bytes / mib).toStringAsFixed(1)} MiB';
  return '${(bytes / gib).toStringAsFixed(2)} GiB';
}