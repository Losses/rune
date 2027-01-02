import 'dart:async';

import 'package:fluent_ui/fluent_ui.dart';

import '../../../../bindings/bindings.dart';
import '../../../../l10n/app_localizations.dart';
import '../../../../utils/api/assets.dart';
import '../../../../utils/api/request_failure.dart';
import '../../../../utils/dialogs/information/error.dart';
import '../../../../utils/l10n.dart';
import '../../../../widgets/settings/settings_block.dart';
import '../../../settings_system/widgets/asset_manifest_dialog.dart';

/// Laboratory setting for selecting the built-in default catalog, configuring
/// a custom HTTPS catalog URL, or disabling offline downloads.
class OfflineDataSourceSettings extends StatefulWidget {
  const OfflineDataSourceSettings({super.key, this.api});

  /// Injectable API backend for widget tests; defaults to [RinfAssetsApi].
  final AssetsApi? api;

  @override
  State<OfflineDataSourceSettings> createState() =>
      _OfflineDataSourceSettingsState();
}

class _OfflineDataSourceSettingsState extends State<OfflineDataSourceSettings> {
  late final AssetsApi _api;
  int _revision = 0;
  AssetManifestSourceMode _sourceMode = AssetManifestSourceMode.defaultSource;
  String? _manifestUrl;
  bool _loaded = false;
  bool _loading = true;
  String? _loadError;
  bool _busy = false;
  bool _refreshing = false;

  @override
  void initState() {
    super.initState();
    _api = widget.api ?? const RinfAssetsApi();
    unawaited(_load());
  }

  Future<void> _load() async {
    final rev = _revision;
    if (mounted) {
      setState(() {
        _loading = true;
        _loadError = null;
      });
    }
    try {
      final resp = await _api.listAssets();
      if (!mounted || rev != _revision) return;
      setState(() {
        _sourceMode = resp.sourceMode;
        _manifestUrl = resp.manifestUrl;
        _loaded = true;
        _loading = false;
        _loadError = null;
      });
    } on Object catch (error) {
      if (!mounted || rev != _revision) return;
      setState(() {
        _loaded = false;
        _loading = false;
        _loadError = error.toString();
      });
    }
  }

  Future<void> _configure() async {
    if (_busy || !_loaded) return;
    final result = await showAssetManifestDialog(
      context,
      initialSourceMode: _sourceMode,
      initialUrl: _manifestUrl,
    );
    if (result == null || !mounted) return;

    final rev = ++_revision;
    setState(() => _busy = true);
    Object? failure;
    try {
      final resp = await _api.setAssetManifestUrl(
        sourceMode: result.sourceMode,
        url: result.url,
      );
      if (!mounted || rev != _revision) return;
      setState(() {
        _sourceMode = resp.sourceMode;
        _manifestUrl = resp.manifestUrl;
      });
      if (resp.sourceMode != AssetManifestSourceMode.disabled &&
          resp.manifestUrl != null) {
        await _api.refreshAssetManifest();
      }
    } on Object catch (error) {
      failure = error;
    } finally {
      if (mounted && rev == _revision) {
        setState(() => _busy = false);
      }
    }

    if (failure != null && mounted) {
      await _showFailure(failure);
    }
  }

  Future<void> _checkForUpdates() async {
    if (_refreshing ||
        !_loaded ||
        _sourceMode == AssetManifestSourceMode.disabled) {
      return;
    }
    final rev = _revision;
    setState(() => _refreshing = true);
    Object? failure;
    try {
      final resp = await _api.refreshAssetManifest();
      if (!mounted || rev != _revision) return;
      setState(() {
        _sourceMode = resp.sourceMode;
        _manifestUrl = resp.manifestUrl;
      });
    } on Object catch (error) {
      failure = error;
    } finally {
      if (mounted) {
        setState(() => _refreshing = false);
      }
    }

    if (failure != null && mounted && rev == _revision) {
      await _showFailure(failure);
    }
  }

  Future<void> _showFailure(Object failure) {
    if (failure is RequestFailure) {
      return showRequestFailureDialog(context, failure);
    }
    return showErrorDialog(
      context: context,
      title: S.of(context).offlineDataSource,
      errorMessage: failure.toString(),
    );
  }

  String _subtitle(AppLocalizations s) {
    if (_loadError != null) {
      return s.error(_loadError!);
    }
    if (!_loaded) {
      return s.offlineDataConnecting;
    }
    return switch (_sourceMode) {
      AssetManifestSourceMode.defaultSource =>
        s.offlineDataSourceBuiltInDefault,
      AssetManifestSourceMode.custom =>
        (_manifestUrl != null && _manifestUrl!.isNotEmpty)
            ? _manifestUrl!
            : s.offlineDataSourceBuiltInDefault,
      AssetManifestSourceMode.disabled => s.offlineDataSourceDisabled,
    };
  }

  @override
  Widget build(BuildContext context) {
    final s = S.of(context);
    final busyAny = _busy || _refreshing || _loading;

    return SettingsBlock(
      title: s.offlineDataSource,
      subtitle: _subtitle(s),
      child: Wrap(
        spacing: 8,
        runSpacing: 8,
        crossAxisAlignment: WrapCrossAlignment.center,
        children: [
          if (_loadError != null)
            Button(
              onPressed: busyAny ? null : _load,
              child: Text(s.offlineDataRetry),
            ),
          Button(
            onPressed: (busyAny || !_loaded) ? null : _configure,
            child: Text(s.offlineDataConfigureSource),
          ),
          if (_loaded && _sourceMode != AssetManifestSourceMode.disabled)
            Button(
              onPressed: busyAny ? null : _checkForUpdates,
              child: Text(s.offlineDataCheckUpdates),
            ),
          if (busyAny)
            const SizedBox(
              width: 16,
              height: 16,
              child: ProgressRing(strokeWidth: 2),
            ),
        ],
      ),
    );
  }
}
