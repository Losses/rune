import 'package:fluent_ui/fluent_ui.dart';
// ignore: deprecated_member_use
import 'package:flutter/material.dart' as material;

import '../../../../utils/l10n.dart';
import '../utils/mix_editor_data.dart';
import '../utils/tone_range_controller.dart';

class ToneRangeSection extends StatefulWidget {
  final ToneRangeController? controller;
  final bool isMini;

  const ToneRangeSection({
    super.key,
    this.controller,
    this.isMini = false,
  });

  @override
  State<ToneRangeSection> createState() => _ToneRangeSectionState();
}

class _ToneRangeSectionState extends State<ToneRangeSection> {
  late final ToneRangeController _controller;

  @override
  void initState() {
    super.initState();
    _controller = widget.controller ?? ToneRangeController();
  }

  @override
  void dispose() {
    if (widget.controller == null) {
      _controller.dispose();
    }
    super.dispose();
  }

  String _formatPercentRange(ToneAxisRange range) {
    final lo = (range.min * 100).round();
    final hi = (range.max * 100).round();
    return '$lo% – $hi%';
  }

  String _formatBpmRange(ToneAxisRange range) {
    return '${range.min.round()} – ${range.max.round()}';
  }

  Widget _buildRangeSlider({
    required BuildContext context,
    required String label,
    required String valueLabel,
    required ToneAxisRange range,
    required int divisions,
    required void Function(double min, double max) onChanged,
  }) {
    final theme = FluentTheme.of(context);
    final accent = theme.accentColor.defaultBrushFor(theme.brightness);
    final header = widget.isMini
        ? Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Text(label, overflow: TextOverflow.ellipsis),
              Text(
                valueLabel,
                style: theme.typography.caption?.copyWith(
                  color: theme.resources.textFillColorSecondary,
                ),
              ),
            ],
          )
        : Row(
            children: [
              Expanded(
                child: Text(label, overflow: TextOverflow.ellipsis),
              ),
              Text(
                valueLabel,
                style: theme.typography.caption?.copyWith(
                  color: theme.resources.textFillColorSecondary,
                ),
              ),
            ],
          );

    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        header,
        material.Material(
          type: material.MaterialType.transparency,
          child: material.SliderTheme(
            data: material.SliderThemeData(
              activeTrackColor: accent,
              inactiveTrackColor: accent.withValues(alpha: 0.24),
              thumbColor: accent,
              overlayColor: accent.withValues(alpha: 0.14),
              trackHeight: 4,
              rangeThumbShape: const material.RoundRangeSliderThumbShape(
                enabledThumbRadius: 7,
              ),
            ),
            child: material.RangeSlider(
              values: material.RangeValues(range.min, range.max),
              min: range.defaultMin,
              max: range.defaultMax,
              divisions: divisions,
              onChanged: (values) => onChanged(values.start, values.end),
            ),
          ),
        ),
      ],
    );
  }

  @override
  Widget build(BuildContext context) {
    final s = S.of(context);
    return ListenableBuilder(
      listenable: _controller,
      builder: (context, _) {
        final ranges = _controller.value;
        return Padding(
          padding: const EdgeInsets.only(bottom: 12),
          child: Expander(
            initiallyExpanded: false,
            header: Row(
              children: [
                Expanded(
                  child: Text(
                    s.toneSection,
                    overflow: TextOverflow.ellipsis,
                  ),
                ),
                if (ranges.hasActiveFilters)
                  HyperlinkButton(
                    onPressed: _controller.reset,
                    child: Text(s.toneReset),
                  ),
              ],
            ),
            content: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                _buildRangeSlider(
                  context: context,
                  label: s.toneEnergy,
                  valueLabel: _formatPercentRange(ranges.energy),
                  range: ranges.energy,
                  divisions: 20,
                  onChanged: _controller.updateEnergy,
                ),
                const SizedBox(height: 8),
                _buildRangeSlider(
                  context: context,
                  label: s.toneMood,
                  valueLabel: _formatPercentRange(ranges.valence),
                  range: ranges.valence,
                  divisions: 20,
                  onChanged: _controller.updateValence,
                ),
                const SizedBox(height: 8),
                _buildRangeSlider(
                  context: context,
                  label: s.toneInstrumentalness,
                  valueLabel: _formatPercentRange(ranges.instrumentalness),
                  range: ranges.instrumentalness,
                  divisions: 20,
                  onChanged: _controller.updateInstrumentalness,
                ),
                const SizedBox(height: 8),
                _buildRangeSlider(
                  context: context,
                  label: s.toneTempo,
                  valueLabel: _formatBpmRange(ranges.bpm),
                  range: ranges.bpm,
                  divisions: 180,
                  onChanged: _controller.updateBpm,
                ),
              ],
            ),
          ),
        );
      },
    );
  }
}
