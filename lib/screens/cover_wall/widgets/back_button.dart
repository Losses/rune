import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/foundation.dart';
import 'package:material_symbols_icons/symbols.dart';

import '../../../widgets/ax_reveal/ax_reveal.dart';
import '../../../widgets/rune_clickable.dart';
import '../../../widgets/playback_controller/cover_wall_button.dart';
import '../../../providers/responsive_providers.dart';

class BackButton extends StatelessWidget {
  const BackButton({
    super.key,
  });

  @override
  Widget build(BuildContext context) {
    final isTouchPlatform =
        !kIsWeb &&
        (defaultTargetPlatform == TargetPlatform.android ||
            defaultTargetPlatform == TargetPlatform.iOS);

    return SmallerOrEqualTo(
      deviceType: DeviceType.mobile,
      builder: (_, isTrue) {
        if (!isTrue && !isTouchPlatform) return Container();

        return SafeArea(
          right: false,
          bottom: false,
          child: Padding(
            padding: const EdgeInsets.only(top: 16, left: 16),
            child: AxReveal0(
              child: RuneClickable(
                onPressed: showCoverArtWall,
                child: Icon(Symbols.arrow_back, size: 24),
              ),
            ),
          ),
        );
      },
    );
  }
}
