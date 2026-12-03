import '../../bindings/bindings.dart';
import 'request_failure.dart';

Future<String> getDeviceAlias() async {
  final rustSignal = await awaitResponse(
    'GetDeviceAliasRequest',
    GetDeviceAliasResponse.rustSignalStream,
    responseCallId: (response) => response.message.callId?.toInt(),
    send: (callId) => GetDeviceAliasRequest(callId: callId).sendSignalToRust(),
  );

  return rustSignal.message.alias;
}

Future<String> setDeviceAlias(String alias) async {
  final rustSignal = await awaitResponse(
    'SetDeviceAliasRequest',
    SetDeviceAliasResponse.rustSignalStream,
    responseCallId: (response) => response.message.callId?.toInt(),
    send: (callId) =>
        SetDeviceAliasRequest(alias: alias, callId: callId).sendSignalToRust(),
  );

  return rustSignal.message.alias;
}
