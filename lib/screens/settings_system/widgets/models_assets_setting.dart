import 'dart:async';

import 'package:fluent_ui/fluent_ui.dart';

import '../../../bindings/bindings.dart';
import '../../../l10n/app_localizations.dart';
import '../../../utils/api/assets.dart';
import '../../../utils/api/request_failure.dart';
import '../../../utils/dialogs/information/confirm.dart';
import '../../../utils/dialogs/information/error.dart';
import '../../../utils/l10n.dart';
import '../../../widgets/settings/settings_block.dart';
import '../../../widgets/settings/settings_block_title.dart';
import '../../../widgets/settings/settings_group.dart';

/// Formats a byte count using binary IEC units (`B`, `KiB`, `MiB`, `GiB`) with
/// a non-breaking space so narrow layouts never split value and unit.
String formatAssetBytes(int bytes) {
  if (bytes < 1024) return '$bytes\u00A0B';
  if (bytes < 1024 * 1024) {
    return '${(bytes / 1024).toStringAsFixed(1)}\u00A0KiB';
  }
  if (bytes < 1024 * 1024 * 1024) {
    return '${(bytes / (1024 * 1024)).toStringAsFixed(1)}\u00A0MiB';
  }
  return '${(bytes / (1024 * 1024 * 1024)).toStringAsFixed(2)}\u00A0GiB';
}

bool _isActiveState(AssetDownloadState state) {
  return state == AssetDownloadState.connecting ||
      state == AssetDownloadState.downloading ||
      state == AssetDownloadState.verifying ||
      state == AssetDownloadState.extracting;
}

bool _isTerminalState(AssetDownloadState state) {
  return state == AssetDownloadState.completed ||
      state == AssetDownloadState.failed ||
      state == AssetDownloadState.cancelled;
}

bool _isPrimaryUserAsset(String id) {
  return id == 'ipadic' || id == 'semantic-tone-285d';
}

/// Native frameless Rune settings group for user-facing offline data items
/// (`Settings -> System`).
///
/// Uses the same `SettingsGroup` spacing and `SettingsBlock` /
/// `SettingsBlockTitle` rhythm as `Language` and `Performance level`. Catalog
/// source configuration lives in `Settings -> Laboratory -> System`.
class ModelsAssetsSetting extends StatefulWidget {
  const ModelsAssetsSetting({super.key, this.api});

  /// Injectable API backend for widget tests; defaults to [RinfAssetsApi].
  final AssetsApi? api;

  @override
  State<ModelsAssetsSetting> createState() => _ModelsAssetsSettingState();
}

class _ModelsAssetsSettingState extends State<ModelsAssetsSetting> {
  late final AssetsApi _api;
  StreamSubscription<AssetDownloadProgressEvent>? _progressSub;

  int _listRequestId = 0;
  final Map<String, int> _progressSeq = <String, int>{};
  bool _loading = true;
  AssetManifestSourceMode _sourceMode = AssetManifestSourceMode.defaultSource;
  String? _manifestUrl;
  List<AssetStatusEntry> _assets = const [];

  @override
  void initState() {
    super.initState();
    _api = widget.api ?? const RinfAssetsApi();
    _progressSub = _api.progressStream.listen(_handleProgressEvent);
    unawaited(_loadAssets());
  }

  @override
  void dispose() {
    unawaited(_progressSub?.cancel());
    super.dispose();
  }

  void _handleProgressEvent(AssetDownloadProgressEvent event) {
    if (!mounted) return;
    final idx = _assets.indexWhere((a) => a.id == event.assetId);
    if (idx >= 0) {
      final current = _assets[idx];
      final isLateNonTerminal =
          (current.downloadState == AssetDownloadState.failed ||
              current.downloadState == AssetDownloadState.cancelled) &&
          (event.state == AssetDownloadState.downloading ||
              event.state == AssetDownloadState.verifying ||
              event.state == AssetDownloadState.extracting);
      if (!isLateNonTerminal) {
        _progressSeq[event.assetId] = (_progressSeq[event.assetId] ?? 0) + 1;
        final active = _isActiveState(event.state);
        final next = AssetStatusEntry(
          id: current.id,
          activeSource: current.activeSource,
          installedExternally: current.installedExternally,
          installedVersion: current.installedVersion,
          installedSha256: current.installedSha256,
          installedSizeBytes: current.installedSizeBytes,
          installedDiskSizeBytes: current.installedDiskSizeBytes,
          availableInManifest: current.availableInManifest,
          manifestVersion: current.manifestVersion,
          manifestSha256: current.manifestSha256,
          manifestSizeBytes: current.manifestSizeBytes,
          updateAvailable: current.updateAvailable,
          canDownload: active ? false : current.canDownload,
          downloadState: event.state,
          bytesDownloaded: event.bytesDownloaded,
          totalBytes: event.totalBytes ?? current.totalBytes,
          lastError: event.state == AssetDownloadState.failed
              ? current.lastError
              : null,
        );
        setState(() {
          final updated = List<AssetStatusEntry>.of(_assets);
          updated[idx] = next;
          _assets = updated;
        });
      }
    }
    if (_isTerminalState(event.state)) {
      unawaited(_loadAssets(showError: false));
    }
  }

  Future<void> _loadAssets({bool showError = true}) async {
    final reqId = ++_listRequestId;
    final startSeq = Map<String, int>.of(_progressSeq);
    try {
      final resp = await _api.listAssets();
      if (!mounted || reqId != _listRequestId) return;
      final liveById = <String, AssetStatusEntry>{
        for (final entry in _assets) entry.id: entry,
      };
      final merged = <AssetStatusEntry>[
        for (final incoming in resp.assets)
          _mergeLiveProgress(incoming, liveById[incoming.id], startSeq),
      ];
      setState(() {
        _sourceMode = resp.sourceMode;
        _manifestUrl = resp.manifestUrl;
        _assets = merged;
        _loading = false;
      });
    } on Object catch (error) {
      if (!mounted || reqId != _listRequestId) return;
      setState(() => _loading = false);
      if (showError) {
        await _showFailure(error);
      }
    }
  }

  AssetStatusEntry _mergeLiveProgress(
    AssetStatusEntry incoming,
    AssetStatusEntry? live,
    Map<String, int> startSeq,
  ) {
    if (live == null) return incoming;
    final currentSeq = _progressSeq[incoming.id] ?? 0;
    final snapshotSeq = startSeq[incoming.id] ?? 0;
    if (currentSeq > snapshotSeq && _isActiveState(live.downloadState)) {
      return AssetStatusEntry(
        id: incoming.id,
        activeSource: incoming.activeSource,
        installedExternally: incoming.installedExternally,
        installedVersion: incoming.installedVersion,
        installedSha256: incoming.installedSha256,
        installedSizeBytes: incoming.installedSizeBytes,
        installedDiskSizeBytes: incoming.installedDiskSizeBytes,
        availableInManifest: incoming.availableInManifest,
        manifestVersion: incoming.manifestVersion,
        manifestSha256: incoming.manifestSha256,
        manifestSizeBytes: incoming.manifestSizeBytes,
        updateAvailable: incoming.updateAvailable,
        canDownload: false,
        downloadState: live.downloadState,
        bytesDownloaded: live.bytesDownloaded,
        totalBytes: live.totalBytes ?? incoming.totalBytes,
        lastError: null,
      );
    }
    return incoming;
  }

  bool _isVisible(AssetStatusEntry asset) {
    return _isPrimaryUserAsset(asset.id) ||
        asset.availableInManifest ||
        asset.installedExternally ||
        asset.activeSource != AssetActiveSource.none ||
        _isActiveState(asset.downloadState);
  }

  Future<void> _downloadAsset(String assetId) async {
    try {
      final resp = await _api.downloadAsset(assetId);
      if (!mounted) return;
      setState(() {
        _assets = _replaceEntry(_assets, resp.asset);
      });
      unawaited(_loadAssets(showError: false));
    } on RequestFailure catch (failure) {
      if (!mounted) return;
      await _loadAssets(showError: false);
      if (failure.kind == RequestErrorKind.conflict || !mounted) return;
      await _showFailure(failure);
    } on Object catch (error) {
      if (!mounted) return;
      await _loadAssets(showError: false);
      if (!mounted) return;
      await _showFailure(error);
    }
  }

  Future<void> _cancelDownload(String assetId) async {
    try {
      await _api.cancelAssetDownload(assetId);
      if (!mounted) return;
      await _loadAssets(showError: false);
    } on Object catch (error) {
      if (!mounted) return;
      await _loadAssets(showError: false);
      if (!mounted) return;
      await _showFailure(error);
    }
  }

  Future<void> _removeAsset(AssetStatusEntry asset) async {
    final s = S.of(context);
    final displayName = _assetTitle(s, asset.id);
    final confirmed = await showConfirmDialog(
      context: context,
      title: s.offlineDataRemoveTitle,
      subtitle: s.offlineDataRemoveMessage(displayName),
      yesLabel: s.offlineDataRemove,
      noLabel: s.cancel,
    );
    if (confirmed != true || !mounted) return;

    try {
      final resp = await _api.removeAsset(asset.id);
      if (!mounted) return;
      setState(() {
        _assets = _replaceEntry(_assets, resp.asset);
      });
      unawaited(_loadAssets(showError: false));
    } on Object catch (error) {
      if (!mounted) return;
      await _loadAssets(showError: false);
      if (!mounted) return;
      await _showFailure(error);
    }
  }

  Future<void> _showAssetErrorDetails(AssetStatusEntry asset) {
    final s = S.of(context);
    return showErrorDialog(
      context: context,
      title: _assetTitle(s, asset.id),
      errorMessage: s.offlineDataDownloadFailed,
      technicalDetails: asset.lastError,
    );
  }

  Future<void> _showFailure(Object error) {
    final s = S.of(context);
    if (error is RequestFailure) {
      return showRequestFailureDialog(context, error);
    }
    return showErrorDialog(
      context: context,
      title: s.offlineDataDownloadFailed,
      errorMessage: error.toString(),
    );
  }

  List<AssetStatusEntry> _replaceEntry(
    List<AssetStatusEntry> list,
    AssetStatusEntry updated,
  ) {
    final idx = list.indexWhere((a) => a.id == updated.id);
    if (idx < 0) return [...list, updated];
    final next = List<AssetStatusEntry>.of(list);
    next[idx] = updated;
    return next;
  }

  String _assetTitle(AppLocalizations s, String id) {
    return switch (id) {
      'ipadic' => s.offlineDataJapaneseTitle,
      'semantic-tone-285d' => s.offlineDataAudioTitle,
      'semantic-tone-sae' => s.offlineDataMoodConceptsTitle,
      'semantic-tone-clap' => s.offlineDataTextSearchTitle,
      _ => id,
    };
  }

  String _assetDescription(AppLocalizations s, String id) {
    return switch (id) {
      'ipadic' => s.offlineDataJapaneseSubtitle,
      'semantic-tone-285d' => s.offlineDataAudioSubtitle,
      'semantic-tone-sae' => s.offlineDataMoodConceptsSubtitle,
      'semantic-tone-clap' => s.offlineDataTextSearchSubtitle,
      _ => s.offlineDataOptionalSubtitle,
    };
  }

  String _statusText(AppLocalizations s, AssetStatusEntry asset) {
    final downloaded = formatAssetBytes(asset.bytesDownloaded.toInt());
    final total = asset.totalBytes?.toInt();
    switch (asset.downloadState) {
      case AssetDownloadState.connecting:
        return s.offlineDataConnecting;
      case AssetDownloadState.downloading:
        if (total != null && total > 0) {
          final pct =
              ((asset.bytesDownloaded.toInt() / total).clamp(0.0, 1.0) * 100)
                  .round();
          return s.offlineDataDownloading(
            pct,
            downloaded,
            formatAssetBytes(total),
          );
        }
        return s.offlineDataDownloadingUnknown(downloaded);
      case AssetDownloadState.verifying:
        return s.offlineDataVerifying;
      case AssetDownloadState.extracting:
        return s.offlineDataInstalling;
      case AssetDownloadState.failed:
        return s.offlineDataDownloadFailed;
      case AssetDownloadState.idle:
      case AssetDownloadState.completed:
      case AssetDownloadState.cancelled:
        break;
    }

    final manifestSize = asset.manifestSizeBytes?.toInt();
    final diskSize =
        asset.installedDiskSizeBytes?.toInt() ??
        asset.installedSizeBytes?.toInt();

    if (asset.updateAvailable) {
      final size = manifestSize ?? diskSize ?? 0;
      if (size > 0) {
        return s.offlineDataUpdateAvailableSize(formatAssetBytes(size));
      }
      return s.offlineDataUpdate;
    }
    if (asset.installedExternally) {
      if (diskSize != null && diskSize > 0) {
        return s.offlineDataDownloadedOnDisk(formatAssetBytes(diskSize));
      }
      return s.offlineDataDownloaded;
    }
    if (asset.activeSource == AssetActiveSource.embedded ||
        asset.activeSource == AssetActiveSource.bundled) {
      return s.offlineDataBuiltIn;
    }
    if (_sourceMode == AssetManifestSourceMode.disabled ||
        (_manifestUrl == null && !asset.availableInManifest)) {
      return s.offlineDataDisabledHint;
    }
    if (asset.availableInManifest && manifestSize != null && manifestSize > 0) {
      return s.offlineDataNotDownloadedSize(formatAssetBytes(manifestSize));
    }
    return s.offlineDataReadyToDownload;
  }

  double? _progressValue(AssetStatusEntry asset) {
    if (asset.downloadState != AssetDownloadState.downloading) return null;
    final total = asset.totalBytes?.toInt();
    if (total == null || total <= 0) return null;
    return (asset.bytesDownloaded.toInt() / total).clamp(0.0, 1.0) * 100.0;
  }

  Widget _buildBlock(AppLocalizations s, AssetStatusEntry asset) {
    final title = _assetTitle(s, asset.id);
    final subtitle = s.offlineDataItemSubtitle(
      _assetDescription(s, asset.id),
      _statusText(s, asset),
    );
    final active = _isActiveState(asset.downloadState);
    if (active) {
      return SettingsBlock(
        title: title,
        subtitle: subtitle,
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          mainAxisSize: MainAxisSize.min,
          children: [
            ConstrainedBox(
              constraints: const BoxConstraints(maxWidth: 280),
              child: SizedBox(
                width: double.infinity,
                child: ProgressBar(value: _progressValue(asset)),
              ),
            ),
            const SizedBox(height: 10),
            Button(
              onPressed: () => _cancelDownload(asset.id),
              child: Text(s.cancel),
            ),
          ],
        ),
      );
    }

    final failed = asset.downloadState == AssetDownloadState.failed;
    final hasDetails =
        failed && asset.lastError != null && asset.lastError!.trim().isNotEmpty;
    final actions = <Widget>[
      if (asset.canDownload)
        FilledButton(
          onPressed: () => _downloadAsset(asset.id),
          child: Text(
            asset.updateAvailable
                ? s.offlineDataUpdate
                : (failed ? s.offlineDataRetry : s.offlineDataDownload),
          ),
        ),
      if (hasDetails)
        Button(
          onPressed: () => _showAssetErrorDetails(asset),
          child: Text(s.offlineDataDetails),
        ),
      if (asset.installedExternally)
        Button(
          onPressed: () => _removeAsset(asset),
          child: Text(s.offlineDataRemove),
        ),
    ];

    if (actions.isEmpty) {
      return SettingsBlockTitle(title: title, subtitle: subtitle);
    }

    final child = actions.length == 1
        ? actions.first
        : Wrap(spacing: 8, runSpacing: 8, children: actions);
    return SettingsBlock(title: title, subtitle: subtitle, child: child);
  }

  @override
  Widget build(BuildContext context) {
    final s = S.of(context);
    final visibleAssets = _assets.where(_isVisible).toList();

    final children = <Widget>[
      if (_loading)
        const Padding(
          padding: EdgeInsets.symmetric(vertical: 12),
          child: Align(
            alignment: Alignment.centerLeft,
            child: SizedBox(
              width: 20,
              height: 20,
              child: ProgressRing(strokeWidth: 2),
            ),
          ),
        )
      else
        for (final asset in visibleAssets) _buildBlock(s, asset),
    ];

    return SettingsGroup(title: s.offlineData, children: children);
  }
}
