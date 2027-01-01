import 'dart:async';

import 'package:rinf/rinf.dart';
import 'package:fluent_ui/fluent_ui.dart';
import 'package:material_symbols_icons/symbols.dart';

import '../../../bindings/bindings.dart';
import '../../../utils/android_multicast_lock.dart';
import '../../../utils/l10n.dart';
import '../../../widgets/settings/settings_tile_title.dart';

class DiscoveredDevicesList extends StatefulWidget {
  const DiscoveredDevicesList({
    super.key,
    required this.onSelected,
    this.initialDevices,
  });

  /// Called when the user chooses to pair with a device that has an address.
  final void Function(DiscoveredDeviceMessage) onSelected;

  /// Devices to show without discovering any, for a preview.
  final List<DiscoveredDeviceMessage>? initialDevices;

  @override
  State<DiscoveredDevicesList> createState() => _DiscoveredDevicesListState();
}

class _DiscoveredDevicesListState extends State<DiscoveredDevicesList>
    with WidgetsBindingObserver {
  String? _selectedFingerprint;
  List<DiscoveredDeviceMessage> _devices = [];
  Timer? _pollingTimer;
  bool _discoveryStarted = false;
  bool _isActive = true;
  bool _appInForeground = true;
  StreamSubscription<RustSignalPack<GetDiscoveredDeviceResponse>>?
  _subscription;

  @override
  void initState() {
    super.initState();
    final initial = widget.initialDevices;
    if (initial != null) {
      _devices = initial;
      return;
    }
    WidgetsBinding.instance.addObserver(this);
    _startListening();
    _startDiscovery();
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    if (widget.initialDevices != null) return;
    switch (state) {
      case AppLifecycleState.resumed:
        if (_appInForeground) return;
        _appInForeground = true;
        if (_isActive) {
          unawaited(setAndroidMulticastLock(true, holder: this));
          if (_discoveryStarted) {
            StartListeningRequest(alias: 'discovery').sendSignalToRust();
          }
          _startPolling();
          _fetchDevices();
        }
      case AppLifecycleState.paused:
      case AppLifecycleState.hidden:
      case AppLifecycleState.detached:
        _appInForeground = false;
        _pollingTimer?.cancel();
        _pollingTimer = null;
        unawaited(setAndroidMulticastLock(false, holder: this));
      case AppLifecycleState.inactive:
        break;
    }
  }

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    if (widget.initialDevices != null) return;
    final routeActive = ModalRoute.of(context)?.isCurrent ?? true;
    final tickerEnabled = TickerMode.valuesOf(context).enabled;
    final nextActive = routeActive && tickerEnabled;
    if (_isActive == nextActive) return;
    _isActive = nextActive;
    if (_isActive && _appInForeground) {
      unawaited(setAndroidMulticastLock(true, holder: this));
      if (_discoveryStarted) {
        StartListeningRequest(alias: 'discovery').sendSignalToRust();
      }
      _startPolling();
      _fetchDevices();
    } else if (!_isActive) {
      _pollingTimer?.cancel();
      _pollingTimer = null;
      unawaited(setAndroidMulticastLock(false, holder: this));
    }
  }

  void _startListening() {
    _subscription = GetDiscoveredDeviceResponse.rustSignalStream.listen(
      _onData,
    );
  }

  void _startPolling() {
    if (_pollingTimer != null) return;
    _pollingTimer = Timer.periodic(const Duration(seconds: 2), (_) {
      if (mounted && _isActive) {
        _fetchDevices();
      }
    });
  }

  void _startDiscovery() {
    if (_discoveryStarted) return;
    _discoveryStarted = true;
    unawaited(setAndroidMulticastLock(true, holder: this));
    StartListeningRequest(alias: 'discovery').sendSignalToRust();

    _startPolling();
    _fetchDevices();
  }

  Future<void> _fetchDevices() async {
    GetDiscoveredDeviceRequest().sendSignalToRust();
  }

  void _onData(RustSignalPack<GetDiscoveredDeviceResponse> response) {
    if (!mounted) return;
    setState(() {
      _devices = response.message.devices;
    });
  }

  @override
  void dispose() {
    _pollingTimer?.cancel();
    _pollingTimer = null;

    if (widget.initialDevices == null) {
      WidgetsBinding.instance.removeObserver(this);
      final stopRequest = StopListeningRequest();
      stopRequest.sendSignalToRust();
      unawaited(setAndroidMulticastLock(false, holder: this));
      _subscription?.cancel();
    }

    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final s = S.of(context);

    if (_devices.isEmpty) {
      return Center(child: Text(s.noDevicesFound));
    }

    return ListView.builder(
      itemCount: _devices.length,
      itemBuilder: (context, index) {
        final device = _devices[index];
        final isSelected = _selectedFingerprint == device.fingerprint;

        return ListTile.selectable(
          title: SettingsTileTitle(
            icon: deviceTypeToIcon(device.deviceType),
            title: device.alias,
            subtitle: device.deviceModel,
            showActions: isSelected,
            actionsBuilder: (context) => Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Row(
                  mainAxisAlignment: MainAxisAlignment.end,
                  children: [
                    Flexible(
                      child: Button(
                        onPressed: device.addresses.isEmpty
                            ? null
                            : () => widget.onSelected(device),
                        child: Text(s.pair),
                      ),
                    ),
                  ],
                ),
              ],
            ),
          ),
          selected: isSelected,
          onSelectionChange: (v) =>
              setState(() => _selectedFingerprint = device.fingerprint),
        );
      },
    );
  }
}

IconData deviceTypeToIcon(DeviceTypeMessage deviceType) {
  switch (deviceType) {
    case DeviceTypeMessage.mobile:
      return Symbols.smartphone;
    case DeviceTypeMessage.desktop:
      return Symbols.computer;
    case DeviceTypeMessage.web:
      return Symbols.public;
    case DeviceTypeMessage.headless:
      return Symbols.psychology_alt;
    case DeviceTypeMessage.server:
      return Symbols.host;
    case DeviceTypeMessage.unknown:
      return Symbols.help;
  }
}
