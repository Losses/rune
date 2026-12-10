import 'dart:io';

import 'package:flutter/foundation.dart';

import 'request_failure.dart';
import '../../bindings/bindings.dart';

Future<List<SemanticTagFrequency>> listSemanticTags() async {
  if (!kIsWeb && Platform.environment['FLUTTER_TEST'] == 'true') {
    return const [];
  }
  try {
    final response = await awaitResponse(
      'ListSemanticTagsRequest',
      ListSemanticTagsResponse.rustSignalStream,
      timeout: const Duration(seconds: 3),
      responseCallId: (response) => response.message.callId?.toInt(),
      send: (callId) =>
          ListSemanticTagsRequest(callId: callId).sendSignalToRust(),
    );
    return response.message.tags;
  } catch (_) {
    return const [];
  }
}
