import 'package:flutter/services.dart';

/// Queries the native platform for the GPU currently used to render Rune.
class GpuInfo {
  static const String channelName = 'ci.not.rune/gpu_info';
  static const MethodChannel _defaultChannel = MethodChannel(channelName);

  /// Returns the renderer GPU name reported by the host platform, or `null`
  /// when unavailable or unsupported.
  static Future<String?> getRendererGpu({MethodChannel? channel}) async {
    try {
      final result =
          await (channel ?? _defaultChannel).invokeMethod<String>(
        'getRendererGpu',
      );
      final trimmed = result?.trim();
      if (trimmed == null || trimmed.isEmpty) {
        return null;
      }
      return trimmed;
    } on MissingPluginException {
      return null;
    } on PlatformException {
      return null;
    }
  }
}
