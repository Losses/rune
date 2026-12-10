import 'package:fluent_ui/fluent_ui.dart';

import 'mix_editor_data.dart';

class ToneRangeController extends ChangeNotifier {
  ToneRangesData _value;

  ToneRangeController([ToneRangesData value = const ToneRangesData()])
    : _value = value;

  ToneRangesData get value => _value;

  set value(ToneRangesData next) {
    if (_value != next) {
      _value = next;
      notifyListeners();
    }
  }

  ToneAxisRange _normalizeRange(
    ToneAxisRange current,
    double min,
    double max,
  ) {
    final lo = (min <= max ? min : max)
        .clamp(current.defaultMin, current.defaultMax)
        .toDouble();
    final hi = (min <= max ? max : min)
        .clamp(current.defaultMin, current.defaultMax)
        .toDouble();
    return current.copyWith(min: lo, max: hi);
  }

  void updateEnergy(double min, double max) {
    value = _value.copyWith(
      energy: _normalizeRange(_value.energy, min, max),
    );
  }

  void updateValence(double min, double max) {
    value = _value.copyWith(
      valence: _normalizeRange(_value.valence, min, max),
    );
  }

  void updateInstrumentalness(double min, double max) {
    value = _value.copyWith(
      instrumentalness: _normalizeRange(_value.instrumentalness, min, max),
    );
  }

  void updateBpm(double min, double max) {
    value = _value.copyWith(
      bpm: _normalizeRange(_value.bpm, min, max),
    );
  }

  void reset() {
    value = const ToneRangesData();
  }
}
