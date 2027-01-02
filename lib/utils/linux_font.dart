import 'dart:ffi';
import 'dart:io';

import 'package:ffi/ffi.dart';

const int _fcMatchPattern = 0;
const int _fcResultMatch = 0;

typedef _FcConfigGetCurrentNative = Pointer<Void> Function();
typedef _FcConfigGetCurrent = Pointer<Void> Function();

typedef _FcInitLoadConfigAndFontsNative = Pointer<Void> Function();
typedef _FcInitLoadConfigAndFonts = Pointer<Void> Function();

typedef _FcConfigDestroyNative = Void Function(Pointer<Void>);
typedef _FcConfigDestroy = void Function(Pointer<Void>);

typedef _FcNameParseNative = Pointer<Void> Function(Pointer<Utf8>);
typedef _FcNameParse = Pointer<Void> Function(Pointer<Utf8>);

typedef _FcConfigSubstituteNative =
    Int32 Function(Pointer<Void>, Pointer<Void>, Int32);
typedef _FcConfigSubstitute = int Function(Pointer<Void>, Pointer<Void>, int);

typedef _FcDefaultSubstituteNative = Void Function(Pointer<Void>);
typedef _FcDefaultSubstitute = void Function(Pointer<Void>);

typedef _FcFontMatchNative =
    Pointer<Void> Function(Pointer<Void>, Pointer<Void>, Pointer<Int32>);
typedef _FcFontMatch =
    Pointer<Void> Function(Pointer<Void>, Pointer<Void>, Pointer<Int32>);

typedef _FcPatternGetStringNative =
    Int32 Function(Pointer<Void>, Pointer<Utf8>, Int32, Pointer<Pointer<Utf8>>);
typedef _FcPatternGetString =
    int Function(Pointer<Void>, Pointer<Utf8>, int, Pointer<Pointer<Utf8>>);

typedef _FcPatternDestroyNative = Void Function(Pointer<Void>);
typedef _FcPatternDestroy = void Function(Pointer<Void>);

/// Extracts the first non-empty font family name from Fontconfig output,
/// which may contain a comma-separated fallback list.
String? parseFontconfigFamily(String output) {
  for (final rawFamily in output.split(',')) {
    final family = rawFamily.trim();
    if (family.isNotEmpty) {
      return family;
    }
  }
  return null;
}

DynamicLibrary? _openFontconfigLibrary() {
  try {
    final processLib = DynamicLibrary.process();
    if (processLib.providesSymbol('FcFontMatch')) {
      return processLib;
    }
  } catch (_) {
    // Fall through to opening the shared library directly.
  }

  try {
    return DynamicLibrary.open('libfontconfig.so.1');
  } catch (_) {
    return null;
  }
}

String? _queryFontconfigDefaultFamily() {
  final lib = _openFontconfigLibrary();
  if (lib == null) return null;

  final fcConfigGetCurrent = lib
      .lookupFunction<_FcConfigGetCurrentNative, _FcConfigGetCurrent>(
        'FcConfigGetCurrent',
      );
  final fcInitLoadConfigAndFonts = lib
      .lookupFunction<
        _FcInitLoadConfigAndFontsNative,
        _FcInitLoadConfigAndFonts
      >('FcInitLoadConfigAndFonts');
  final fcConfigDestroy = lib
      .lookupFunction<_FcConfigDestroyNative, _FcConfigDestroy>(
        'FcConfigDestroy',
      );
  final fcNameParse = lib.lookupFunction<_FcNameParseNative, _FcNameParse>(
    'FcNameParse',
  );
  final fcConfigSubstitute = lib
      .lookupFunction<_FcConfigSubstituteNative, _FcConfigSubstitute>(
        'FcConfigSubstitute',
      );
  final fcDefaultSubstitute = lib
      .lookupFunction<_FcDefaultSubstituteNative, _FcDefaultSubstitute>(
        'FcDefaultSubstitute',
      );
  final fcFontMatch = lib.lookupFunction<_FcFontMatchNative, _FcFontMatch>(
    'FcFontMatch',
  );
  final fcPatternGetString = lib
      .lookupFunction<_FcPatternGetStringNative, _FcPatternGetString>(
        'FcPatternGetString',
      );
  final fcPatternDestroy = lib
      .lookupFunction<_FcPatternDestroyNative, _FcPatternDestroy>(
        'FcPatternDestroy',
      );

  Pointer<Void> ownedConfig = nullptr;
  var config = fcConfigGetCurrent();
  if (config == nullptr) {
    config = fcInitLoadConfigAndFonts();
    if (config == nullptr) return null;
    ownedConfig = config;
  }

  Pointer<Utf8>? queryPtr;
  Pointer<Utf8>? familyKeyPtr;
  Pointer<Int32>? resultPtr;
  Pointer<Pointer<Utf8>>? outFamilyPtr;
  Pointer<Void> pattern = nullptr;
  Pointer<Void> matched = nullptr;

  try {
    queryPtr = 'sans-serif'.toNativeUtf8(allocator: calloc);
    familyKeyPtr = 'family'.toNativeUtf8(allocator: calloc);
    resultPtr = calloc<Int32>();
    outFamilyPtr = calloc<Pointer<Utf8>>();

    pattern = fcNameParse(queryPtr);
    if (pattern == nullptr) return null;

    if (fcConfigSubstitute(config, pattern, _fcMatchPattern) == 0) {
      return null;
    }

    fcDefaultSubstitute(pattern);

    matched = fcFontMatch(config, pattern, resultPtr);
    if (matched == nullptr || resultPtr.value != _fcResultMatch) {
      return null;
    }

    final status = fcPatternGetString(matched, familyKeyPtr, 0, outFamilyPtr);
    if (status != _fcResultMatch) return null;

    final familyPtr = outFamilyPtr.value;
    if (familyPtr == nullptr) return null;

    return familyPtr.toDartString();
  } finally {
    if (matched != nullptr) fcPatternDestroy(matched);
    if (pattern != nullptr) fcPatternDestroy(pattern);
    if (ownedConfig != nullptr) fcConfigDestroy(ownedConfig);
    if (outFamilyPtr != null) calloc.free(outFamilyPtr);
    if (resultPtr != null) calloc.free(resultPtr);
    if (familyKeyPtr != null) calloc.free(familyKeyPtr);
    if (queryPtr != null) calloc.free(queryPtr);
  }
}

/// Resolves the Linux default sans-serif font family in-process via
/// `libfontconfig.so.1` using `dart:ffi`.
///
/// Returns `null` on non-Linux platforms, when Fontconfig is unavailable,
/// or when no usable family name is returned.
String? resolveLinuxDefaultFont({
  bool? isLinux,
  String? Function()? queryFontconfig,
}) {
  if (!(isLinux ?? Platform.isLinux)) return null;

  try {
    final rawFamily = (queryFontconfig ?? _queryFontconfigDefaultFamily)();
    if (rawFamily == null) return null;

    return parseFontconfigFamily(rawFamily);
  } catch (_) {
    return null;
  }
}
