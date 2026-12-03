import 'dart:ffi';
import 'dart:io';

import 'package:flutter/foundation.dart' show visibleForTesting;

/// APPMODEL_ERROR_NO_PACKAGE: the process runs without package identity.
const int _appModelErrorNoPackage = 15700;

bool? _cached;

/// Whether this process runs inside an MSIX (Store or sideloaded) package.
/// Store builds cannot run a post-install warmup, so they warm shaders on
/// their first launch instead.
bool isMsixPackage() {
  if (!Platform.isWindows) return false;
  return _cached ??= _queryPackageIdentity();
}

/// Whether a `GetCurrentPackageFullName` result means the process is
/// packaged: anything but APPMODEL_ERROR_NO_PACKAGE, including the
/// ERROR_INSUFFICIENT_BUFFER returned for a zero-length name buffer.
@visibleForTesting
bool msixQueryIndicatesPackage(int result) => result != _appModelErrorNoPackage;

bool _queryPackageIdentity() {
  try {
    final kernel32 = DynamicLibrary.open('kernel32.dll');
    final localAlloc = kernel32
        .lookupFunction<
          Pointer<Void> Function(Uint32, IntPtr),
          Pointer<Void> Function(int, int)
        >('LocalAlloc');
    final localFree = kernel32
        .lookupFunction<
          Pointer<Void> Function(Pointer<Void>),
          Pointer<Void> Function(Pointer<Void>)
        >('LocalFree');
    final getCurrentPackageFullName = kernel32
        .lookupFunction<
          Uint32 Function(Pointer<Uint32>, Pointer<Void>),
          int Function(Pointer<Uint32>, Pointer<Void>)
        >('GetCurrentPackageFullName');
    // LMEM_FIXED: four bytes for the length in/out parameter. Only the
    // result code matters here, not the package name itself.
    final length = localAlloc(0, 4).cast<Uint32>();
    if (length == nullptr) return false;
    try {
      length.value = 0;
      return msixQueryIndicatesPackage(
        getCurrentPackageFullName(length, nullptr),
      );
    } finally {
      localFree(length.cast());
    }
  } on Object {
    return false;
  }
}