import 'request_failure.dart';
import '../../bindings/bindings.dart';

/// Looks up benchmark metrics (uncapped FPS score, performance tier, and driver
/// quirks) for [rendererName] (and optional PCI IDs) via the Rust `gpu_catalog`
/// embedded database.
Future<LookupGpuBenchmarkResponse> lookupGpuBenchmark(
  String rendererName, {
  bool? isMobileHint,
  int? vendorId,
  int? deviceId,
  int? revisionId,
}) async {
  final request = LookupGpuBenchmarkRequest(
    rendererName: rendererName,
    isMobileHint: isMobileHint,
    vendorId: vendorId,
    deviceId: deviceId,
    revisionId: revisionId,
  );

  final rustSignal = await awaitResponse(
    'LookupGpuBenchmarkRequest',
    LookupGpuBenchmarkResponse.rustSignalStream,
    responseCallId: (response) => response.message.callId?.toInt(),
    send: (callId) =>
        request.copyWith(callId: () => callId).sendSignalToRust(),
  );
  return rustSignal.message;
}
