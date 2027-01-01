import 'dart:io';

/// Extracts the first non-empty font family name from `fc-match --format=%{family}`
/// output, which may contain a comma-separated fallback list.
String? parseFontconfigFamily(String stdout) {
  for (final rawFamily in stdout.split(',')) {
    final family = rawFamily.trim();
    if (family.isNotEmpty) {
      return family;
    }
  }
  return null;
}

/// Resolves the Linux default sans-serif font family via `fc-match`.
///
/// Returns `null` on non-Linux platforms, when `fc-match` fails or is
/// unavailable, or when its output contains no usable family name.
String? resolveLinuxDefaultFont({
  bool? isLinux,
  ProcessResult Function(String executable, List<String> arguments)? runSync,
}) {
  if (!(isLinux ?? Platform.isLinux)) return null;

  try {
    final result = (runSync ?? Process.runSync)(
      'fc-match',
      const ['--format=%{family}', 'sans-serif'],
    );
    if (result.exitCode != 0) return null;

    final stdout = result.stdout;
    if (stdout is! String) return null;

    return parseFontconfigFamily(stdout);
  } catch (_) {
    return null;
  }
}
