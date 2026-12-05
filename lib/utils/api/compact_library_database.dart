import 'request_failure.dart';
import '../../bindings/bindings.dart';

class DatabaseMaintenanceResult {
  final int coversNormalized;
  final int provenanceSlimmed;
  final int bytesBefore;
  final int bytesAfter;
  final bool vacuumed;

  const DatabaseMaintenanceResult({
    required this.coversNormalized,
    required this.provenanceSlimmed,
    required this.bytesBefore,
    required this.bytesAfter,
    required this.vacuumed,
  });
}

Future<DatabaseMaintenanceResult> compactLibraryDatabase() async {
  final rustSignal = await awaitResponse(
    'CompactLibraryDatabaseRequest',
    CompactLibraryDatabaseResponse.rustSignalStream,
    responseCallId: (response) => response.message.callId?.toInt(),
    send: (callId) =>
        CompactLibraryDatabaseRequest(callId: callId).sendSignalToRust(),
    // VACUUM on a large library can take minutes.
    timeout: const Duration(minutes: 10),
  );
  final response = rustSignal.message;
  return DatabaseMaintenanceResult(
    coversNormalized: response.coversNormalized.toInt(),
    provenanceSlimmed: response.provenanceSlimmed.toInt(),
    bytesBefore: response.bytesBefore.toInt(),
    bytesAfter: response.bytesAfter.toInt(),
    vacuumed: response.vacuumed,
  );
}