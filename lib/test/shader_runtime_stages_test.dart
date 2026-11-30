import 'dart:io';
import 'dart:math' as math;

import 'package:flutter_test/flutter_test.dart';

/// Every runtime stage the Flutter tool builds for some platform.
const _stages = [
  '--sksl',
  '--runtime-stage-gles',
  '--runtime-stage-gles3',
  '--runtime-stage-vulkan',
  '--runtime-stage-metal',
];

/// The fragment shaders listed under `flutter: shaders:` in pubspec.yaml.
List<String> _bundledShaders() {
  final lines = File('pubspec.yaml').readAsLinesSync();
  final start = lines.indexWhere((line) => line == '  shaders:');
  if (start < 0) throw StateError('pubspec.yaml lists no shaders');
  final shaders = <String>[];
  for (final line in lines.skip(start + 1)) {
    final match = RegExp(r'^    - (\S+\.frag)$').firstMatch(line);
    if (match == null) break;
    shaders.add(match.group(1)!);
  }
  return shaders;
}

/// impellerc from the engine artifacts this test runs on: it sits beside the
/// flutter_tester binary, as the Flutter tool finds it for a build.
File _impellerc() {
  final engineDir = File(Platform.resolvedExecutable).parent;
  final name = Platform.isWindows ? 'impellerc.exe' : 'impellerc';
  final impellerc = File('${engineDir.path}${Platform.pathSeparator}$name');
  if (!impellerc.existsSync()) {
    throw StateError('impellerc is not beside ${Platform.resolvedExecutable}');
  }
  return impellerc;
}

/// Compiles [shader] for every stage; returns impellerc's output when it fails.
Future<String?> _compile(File impellerc, String shader, Directory out) async {
  final name = shader.split('/').last;
  final result = await Process.run(impellerc.path, [
    ..._stages,
    '--iplr',
    '--sl=${out.path}/$name.iplr',
    '--spirv=${out.path}/$name.spirv',
    '--input=$shader',
    '--input-type=frag',
    '--include=${File(shader).parent.path}',
    '--include=${impellerc.parent.path}/shader_lib',
  ]);
  if (result.exitCode == 0) return null;
  return '${result.stdout}\n${result.stderr}';
}

void main() {
  // When impellerc fails on one stage, `flutter build` retries without SkSL
  // and only prints a warning, so the build succeeds and the shader never
  // loads on the Skia backend (flutter-pi on the embedded boards). Release
  // builds run this test first (.github/workflows/build.yml).
  test('every bundled shader compiles for every runtime stage', () async {
    final shaders = _bundledShaders();
    expect(shaders, isNotEmpty);
    final impellerc = _impellerc();
    final out = Directory.systemTemp.createTempSync('rune_shader_stages_');
    final failures = <String>[];
    try {
      final pending = List<String>.of(shaders);
      Future<void> worker() async {
        while (pending.isNotEmpty) {
          final shader = pending.removeLast();
          final error = await _compile(impellerc, shader, out);
          if (error != null) failures.add('$shader:\n$error');
        }
      }

      final workers = math.max(1, math.min(Platform.numberOfProcessors, 8));
      await Future.wait([for (var i = 0; i < workers; i++) worker()]);
    } finally {
      out.deleteSync(recursive: true);
    }
    expect(failures, isEmpty, reason: failures.join('\n\n'));
  }, timeout: const Timeout(Duration(minutes: 15)));
}
