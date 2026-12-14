#ifndef RUNNER_DXBC_CACHE_H_
#define RUNNER_DXBC_CACHE_H_

// Installs a process-local IAT hook on flutter_windows.dll's GetProcAddress
// import so ANGLE's calls to D3DCompile are backed by a persistent on-disk
// DXBC shader cache. Safe to call multiple times (idempotent).
void InstallDxbcDiskCache();

#endif  // RUNNER_DXBC_CACHE_H_
