import 'dart:typed_data';
import 'dart:ui' as ui;

/// Index of the first float uniform after the standard scene uniforms
/// (`uSize`, `uTimeInfo`, `uAudio`, `uBeat`, `uTierInfo`, `uAccent`). Every
/// scene shader includes `state_helpers.glsl` right after them, so `uFrame`
/// starts here and `uHead` follows it.
const int kSceneFrameUniformOffset = 22;

/// Floats in `uFrame` (`state_helpers.glsl`).
const int kSceneFrameFloats = 240;

/// Floats in `uHead` (`state_helpers.glsl`): the leading scene state floats.
const int kSceneHeadFloats = 544;

const int _paramsAt = 0;
const int _paramsLength = 128;
const int _inputsAt = 128;
const int _inputsLength = 32;
const int _shotAt = 160;
const int _shotLength = 16;
const int _lookAt = 176;
const int _lookLength = 8;
const int _postAt = 184;
const int _postLength = 24;
const int _coreAt = 208;
const int _coreLength = 32;

/// The `uFrame` and `uHead` uniform arrays that every scene pass reads.
///
/// Scene shaders read per-frame data (params, inputs, shot, look, post, core
/// scalars) and the first [kSceneHeadFloats] state floats from these uniforms,
/// because a uniform read is one load while a state-texture read is a texture
/// fetch plus a `Float24` decode. The state texture still holds every state
/// float for the lookups whose index comes from data.
class SceneUniforms {
  /// `uFrame` followed by `uHead`, in uniform order.
  final Float32List values = Float32List(kSceneFrameFloats + kSceneHeadFloats);

  /// Fill the block for one frame. Lists shorter than their slot leave the
  /// rest zero, longer ones are cut, and non-finite values become zero, as the
  /// state texture's `Float24` encoding does.
  void write({
    required List<double> params,
    required List<double> inputs,
    required List<double> shot,
    required List<double> look,
    required List<double> post,
    required List<double> core,
    required List<double> state,
  }) {
    _fill(params, _paramsAt, _paramsLength);
    _fill(inputs, _inputsAt, _inputsLength);
    _fill(shot, _shotAt, _shotLength);
    _fill(look, _lookAt, _lookLength);
    _fill(post, _postAt, _postLength);
    _fill(core, _coreAt, _coreLength);
    _fill(state, kSceneFrameFloats, kSceneHeadFloats);
  }

  /// Set a block written by [write], [block], on [shader], whose standard
  /// uniforms come first. The renderer binds the block that went with the
  /// state texture it binds (`StatePacker.uniforms`).
  static void bind(ui.FragmentShader shader, Float32List block) {
    for (var i = 0; i < block.length; i++) {
      shader.setFloat(kSceneFrameUniformOffset + i, block[i]);
    }
  }

  void _fill(List<double> source, int at, int length) {
    final count = source.length < length ? source.length : length;
    for (var i = 0; i < count; i++) {
      final v = source[i];
      values[at + i] = v.isFinite ? v : 0.0;
    }
    for (var i = count; i < length; i++) {
      values[at + i] = 0.0;
    }
  }
}
