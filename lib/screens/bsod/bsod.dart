import 'dart:math';

import 'package:fluent_ui/fluent_ui.dart';
import 'package:material_symbols_icons/symbols.dart';

import '../../utils/color_contrast.dart';
import '../../utils/l10n.dart';
import '../../utils/kept_clear.dart';
import '../../providers/responsive_providers.dart';

class Bsod extends StatelessWidget {
  final String report;

  const Bsod({super.key, required this.report});

  @override
  Widget build(BuildContext context) {
    final theme = FluentTheme.of(context);
    final Color backgroundColor = theme.accentColor.dark;
    final Color foregroundColor = contrastColorFor(backgroundColor);

    return DeviceTypeBuilder(
      deviceType: const [
        DeviceType.band,
        DeviceType.fish,
        DeviceType.dock,
        DeviceType.zune,
        DeviceType.mobile,
        DeviceType.tv
      ],
      builder: (context, deviceType) {
        double fontSizeFactor = 1;

        if (deviceType == DeviceType.zune) {
          fontSizeFactor = 0.8;
        }

        if (deviceType == DeviceType.dock || deviceType == DeviceType.band) {
          return Container(
            color: backgroundColor,
            child: Center(
              child: LayoutBuilder(builder: (context, constraints) {
                final size = min(constraints.maxHeight, constraints.maxWidth);
                return Icon(
                  Symbols.falling,
                  color: foregroundColor,
                  size: size * 0.6,
                );
              }),
            ),
          );
        }

        return Container(
          color: backgroundColor,
          child: Center(
            child: SingleChildScrollView(
              child: Container(
                constraints: const BoxConstraints(maxWidth: 1200),
                padding: const EdgeInsets.all(12) + context.keptClear,
                child: Column(
                  mainAxisAlignment: MainAxisAlignment.center,
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    if (deviceType != DeviceType.fish)
                      Text(
                        "( ˘･з･)",
                        style: theme.typography.display?.apply(
                          fontSizeFactor: fontSizeFactor *
                              (deviceType == DeviceType.zune ? 0.6 : 1),
                          color: foregroundColor,
                        ),
                      ),
                    const SizedBox(height: 24),
                    Container(
                      constraints: const BoxConstraints(maxWidth: 500),
                      child: Text(
                        S.of(context).bsodBody,
                        style: theme.typography.bodyLarge
                            ?.apply(
                              fontSizeFactor: 1.15 * fontSizeFactor,
                              fontWeightDelta: -5,
                              color: foregroundColor,
                            )
                            .merge(
                              const TextStyle(height: 1.4),
                            ),
                      ),
                    ),
                    const SizedBox(height: 16),
                    Container(
                      constraints: const BoxConstraints(maxWidth: 800),
                      child: SelectableText(
                        report,
                        style: theme.typography.body
                            ?.apply(
                              fontSizeFactor: fontSizeFactor,
                              color: foregroundColor,
                            )
                            .merge(
                              const TextStyle(height: 1.5),
                            ),
                      ),
                    ),
                  ],
                ),
              ),
            ),
          ),
        );
      },
    );
  }
}
