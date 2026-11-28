import 'request_failure.dart';
import '../../bindings/bindings.dart';

/// Looks up benchmark metrics (uncapped FPS score and performance tier) for
/// [rendererName] via the Rust `gpu_catalog` embedded database.
Future<LookupGpuBenchmarkResponse> lookupGpuBenchmark(
  String rendererName, {
  bool? isMobileHint,
}) async {
  final request = LookupGpuBenchmarkRequest(
    rendererName: rendererName,
    isMobileHint: isMobileHint,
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
