<#
.SYNOPSIS
  Downloads, verifies, and caches pinned Windows ANGLE DLLs (libEGL.dll and
  libGLESv2.dll) for Rune's visualizer-gl plugin.

.DESCRIPTION
  Fetches the pinned mmozeiko/build-angle release archive for the requested
  architecture (x64 or arm64), verifies its SHA-256 digest, extracts
  libEGL.dll and libGLESv2.dll (plus LICENSE as ANGLE-LICENSE.txt if present),
  verifies PE machine headers, and writes a .version stamp for idempotent
  caching. Outputs the resolved output directory path to stdout.
#>

param(
    [ValidateSet("x64", "arm64")]
    [string]$Arch = "x64",
    [string]$OutDir = ""
)

$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"

# Ensure TLS 1.2+ on Windows PowerShell 5.1 when downloading from GitHub.
[Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12

$ScriptDir = Split-Path -Parent $MyInvocation.MyCommand.Definition
$ProjectRoot = (Resolve-Path (Join-Path $ScriptDir "..")).Path

if ([string]::IsNullOrWhiteSpace($OutDir)) {
    $OutDir = Join-Path $ProjectRoot "packages\rune_gl_texture\windows\angle\$Arch"
}

$AngleRepo = "mmozeiko/build-angle"
$AngleTag = "2026-12-13"

$AngleAssets = @{
    x64 = @{
        Url     = "https://github.com/mmozeiko/build-angle/releases/download/$AngleTag/angle-x64-$AngleTag.zip"
        Sha256  = "655649619ab09bb918db232f0990c957c1fb6659c319ad64478d87af5e70b617"
        Machine = [uint16]0x8664
    }
    arm64 = @{
        Url     = "https://github.com/mmozeiko/build-angle/releases/download/$AngleTag/angle-arm64-$AngleTag.zip"
        Sha256  = "525b622e239b03a12d95926fb0a2f3f54c5e4943534c1f30d8d7d1c90677fa30"
        Machine = [uint16]0xAA64
    }
}

$Asset = $AngleAssets[$Arch]
$ExpectedStamp = "$AngleRepo`:$AngleTag`:$Arch`:$($Asset.Sha256)"
$RequiredDlls = @("libEGL.dll", "libGLESv2.dll")

function Assert-PeMachine {
    param(
        [string]$FilePath,
        [uint16]$ExpectedMachine,
        [string]$ExpectedArch
    )
    if (-not (Test-Path -LiteralPath $FilePath -PathType Leaf)) {
        throw "Missing ANGLE binary: $FilePath"
    }
    $stream = [IO.File]::OpenRead($FilePath)
    $reader = [IO.BinaryReader]::new($stream)
    try {
        if ($reader.ReadUInt16() -ne 0x5A4D) {
            throw "Not a PE binary (missing MZ header): $FilePath"
        }
        $reader.BaseStream.Position = 0x3C
        $peOffset = $reader.ReadInt32()
        if ($peOffset -lt 0 -or $peOffset -gt ($reader.BaseStream.Length - 6)) {
            throw "Invalid PE header offset in: $FilePath"
        }
        $reader.BaseStream.Position = $peOffset
        if ($reader.ReadUInt32() -ne 0x00004550) {
            throw "Invalid PE signature in: $FilePath"
        }
        $machine = $reader.ReadUInt16()
        if ($machine -ne $ExpectedMachine) {
            throw ("Wrong PE architecture in {0}: expected {1} (0x{2:X4}), got 0x{3:X4}" -f $FilePath, $ExpectedArch, $ExpectedMachine, $machine)
        }
    } finally {
        $reader.Dispose()
        $stream.Dispose()
    }
}

New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$ResolvedOutDir = (Resolve-Path -LiteralPath $OutDir).Path
$VersionFile = Join-Path $ResolvedOutDir ".version"

# Idempotent cache check: reuse existing DLLs if version stamp and PE headers match.
$CacheValid = $false
if (Test-Path -LiteralPath $VersionFile -PathType Leaf) {
    $ExistingStamp = (Get-Content -LiteralPath $VersionFile -Raw).Trim()
    if ($ExistingStamp -eq $ExpectedStamp) {
        $AllPresent = $true
        foreach ($dll in $RequiredDlls) {
            $dllPath = Join-Path $ResolvedOutDir $dll
            if (-not (Test-Path -LiteralPath $dllPath -PathType Leaf)) {
                $AllPresent = $false
                break
            }
        }
        if ($AllPresent) {
            foreach ($dll in $RequiredDlls) {
                Assert-PeMachine -FilePath (Join-Path $ResolvedOutDir $dll) -ExpectedMachine $Asset.Machine -ExpectedArch $Arch
            }
            $CacheValid = $true
        }
    }
}

if ($CacheValid) {
    Write-Host "ANGLE ($AngleTag, $Arch) already cached and verified at $ResolvedOutDir" -ForegroundColor Green
    Write-Output $ResolvedOutDir
    exit 0
}

$TempDir = Join-Path ([IO.Path]::GetTempPath()) ("rune-angle-$Arch-" + [guid]::NewGuid().ToString("N"))
$ZipPath = Join-Path $TempDir "angle-$Arch-$AngleTag.zip"
$ExtractDir = Join-Path $TempDir "extract"

New-Item -ItemType Directory -Force -Path $ExtractDir | Out-Null

try {
    Write-Host "Downloading ANGLE ($AngleTag, $Arch) from $($Asset.Url)..." -ForegroundColor Cyan
    Invoke-WebRequest -Uri $Asset.Url -OutFile $ZipPath -UseBasicParsing

    $ActualHash = (Get-FileHash -LiteralPath $ZipPath -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($ActualHash -ne $Asset.Sha256.ToLowerInvariant()) {
        throw "SHA-256 mismatch for $($Asset.Url): expected $($Asset.Sha256), got $ActualHash"
    }
    Write-Host "Verified SHA-256: $ActualHash" -ForegroundColor Green

    Expand-Archive -LiteralPath $ZipPath -DestinationPath $ExtractDir -Force

    foreach ($dll in $RequiredDlls) {
        $preferred = Join-Path $ExtractDir "angle-$Arch\bin\$dll"
        $sourcePath = if (Test-Path -LiteralPath $preferred -PathType Leaf) {
            $preferred
        } else {
            $found = Get-ChildItem -LiteralPath $ExtractDir -Recurse -File -Filter $dll | Select-Object -First 1
            if ($found) { $found.FullName } else { $null }
        }
        if (-not $sourcePath) {
            throw "Required DLL '$dll' not found inside archive $($Asset.Url)"
        }
        $destPath = Join-Path $ResolvedOutDir $dll
        Copy-Item -LiteralPath $sourcePath -Destination $destPath -Force
        Assert-PeMachine -FilePath $destPath -ExpectedMachine $Asset.Machine -ExpectedArch $Arch
    }

    $licenseFile = Get-ChildItem -LiteralPath $ExtractDir -Recurse -File | Where-Object { $_.Name -match '^LICENSE(\.txt)?$' } | Select-Object -First 1
    if ($licenseFile) {
        Copy-Item -LiteralPath $licenseFile.FullName -Destination (Join-Path $ResolvedOutDir "ANGLE-LICENSE.txt") -Force
    }

    Set-Content -LiteralPath $VersionFile -Value $ExpectedStamp -NoNewline -Encoding ASCII
    Write-Host "Installed verified ANGLE ($AngleTag, $Arch) DLLs to $ResolvedOutDir" -ForegroundColor Green
} finally {
    Remove-Item -LiteralPath $TempDir -Recurse -Force -ErrorAction SilentlyContinue
}

Write-Output $ResolvedOutDir
