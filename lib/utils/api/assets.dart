import '../../bindings/bindings.dart';
import 'ensure_node_initialized.dart';
import 'request_failure.dart';

/// Abstraction over the Rust asset management Rinf API, injectable for widget tests.
abstract class AssetsApi {
  /// Broadcast stream of live download, verification, and extraction events.
  Stream<AssetDownloadProgressEvent> get progressStream;

  /// Returns the current asset snapshot including manifest metadata and active sources.
  Future<ListAssetsResponse> listAssets();

  /// Configures the remote asset manifest source mode and optional custom URL.
  Future<SetAssetManifestUrlResponse> setAssetManifestUrl({
    required AssetManifestSourceMode sourceMode,
    String? url,
  });

  /// Fetches and validates the remote manifest from the configured URL.
  Future<RefreshAssetManifestResponse> refreshAssetManifest();

  /// Downloads, verifies, installs, and hot-loads [assetId].
  Future<DownloadAssetResponse> downloadAsset(String assetId);

  /// Cancels an in-flight download for [assetId].
  Future<CancelAssetDownloadResponse> cancelAssetDownload(String assetId);

  /// Removes an externally installed copy of [assetId] and detaches its override.
  Future<RemoveAssetResponse> removeAsset(String assetId);
}

/// Default [AssetsApi] implementation backed by Rinf signals.
class RinfAssetsApi implements AssetsApi {
  const RinfAssetsApi();

  Future<void> _ensureReady(String request) async {
    final ready = await ensureNodeInitialized();
    if (!ready) {
      throw RequestFailure(
        request,
        RequestErrorKind.unavailable,
        'Node is not initialized',
      );
    }
  }

  @override
  Stream<AssetDownloadProgressEvent> get progressStream =>
      AssetDownloadProgressEvent.rustSignalStream.map((event) => event.message);

  @override
  Future<ListAssetsResponse> listAssets() async {
    await _ensureReady('ListAssetsRequest');
    final signal = await awaitResponse(
      'ListAssetsRequest',
      ListAssetsResponse.rustSignalStream,
      responseCallId: (response) => response.message.callId?.toInt(),
      send: (callId) => ListAssetsRequest(callId: callId).sendSignalToRust(),
    );
    return signal.message;
  }

  @override
  Future<SetAssetManifestUrlResponse> setAssetManifestUrl({
    required AssetManifestSourceMode sourceMode,
    String? url,
  }) async {
    await _ensureReady('SetAssetManifestUrlRequest');
    final trimmed = url?.trim();
    final manifestUrl =
        sourceMode == AssetManifestSourceMode.custom &&
            trimmed != null &&
            trimmed.isNotEmpty
        ? trimmed
        : null;
    final signal = await awaitResponse(
      'SetAssetManifestUrlRequest',
      SetAssetManifestUrlResponse.rustSignalStream,
      responseCallId: (response) => response.message.callId?.toInt(),
      send: (callId) => SetAssetManifestUrlRequest(
        sourceMode: sourceMode,
        manifestUrl: manifestUrl,
        callId: callId,
      ).sendSignalToRust(),
    );
    return signal.message;
  }

  @override
  Future<RefreshAssetManifestResponse> refreshAssetManifest() async {
    await _ensureReady('RefreshAssetManifestRequest');
    final signal = await awaitResponse(
      'RefreshAssetManifestRequest',
      RefreshAssetManifestResponse.rustSignalStream,
      responseCallId: (response) => response.message.callId?.toInt(),
      send: (callId) =>
          RefreshAssetManifestRequest(callId: callId).sendSignalToRust(),
    );
    return signal.message;
  }

  @override
  Future<DownloadAssetResponse> downloadAsset(String assetId) async {
    await _ensureReady('DownloadAssetRequest');
    // Large model downloads must not be aborted by the default 30 s timeout.
    final signal = await awaitResponse(
      'DownloadAssetRequest',
      DownloadAssetResponse.rustSignalStream,
      timeout: null,
      responseCallId: (response) => response.message.callId?.toInt(),
      send: (callId) => DownloadAssetRequest(
        assetId: assetId,
        callId: callId,
      ).sendSignalToRust(),
    );
    return signal.message;
  }

  @override
  Future<CancelAssetDownloadResponse> cancelAssetDownload(
    String assetId,
  ) async {
    await _ensureReady('CancelAssetDownloadRequest');
    final signal = await awaitResponse(
      'CancelAssetDownloadRequest',
      CancelAssetDownloadResponse.rustSignalStream,
      responseCallId: (response) => response.message.callId?.toInt(),
      send: (callId) => CancelAssetDownloadRequest(
        assetId: assetId,
        callId: callId,
      ).sendSignalToRust(),
    );
    return signal.message;
  }

  @override
  Future<RemoveAssetResponse> removeAsset(String assetId) async {
    await _ensureReady('RemoveAssetRequest');
    final signal = await awaitResponse(
      'RemoveAssetRequest',
      RemoveAssetResponse.rustSignalStream,
      responseCallId: (response) => response.message.callId?.toInt(),
      send: (callId) => RemoveAssetRequest(
        assetId: assetId,
        callId: callId,
      ).sendSignalToRust(),
    );
    return signal.message;
  }
}
