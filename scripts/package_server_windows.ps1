<#
.SYNOPSIS
  Package Rune Server Windows release binaries into a .zip archive.

.DESCRIPTION
  Verifies rune-server.exe and rune-client.exe exist in -BinDir with matching
  PE32+ executable machine headers, optionally copies PDB symbol files into
  -SymbolsDir, stages binaries alongside LICENSE and packaging/server/README.md
  into Rune-Server-<Tag>-windows-<Arch>/, writes a deterministic POSIX-compliant
  .zip archive and .sha256 sidecar atomically, and prints the archive path and
  SHA-256 hash.
#>

param(
    [Parameter(Mandatory = $true)]
    [ValidatePattern('^[A-Za-z0-9][A-Za-z0-9._+-]*$')]
    [string]$Tag,

    [Parameter(Mandatory = $true)]
    [ValidateSet("amd64", "arm64")]
    [string]$Arch,

    [Parameter(Mandatory = $true)]
    [string]$BinDir,

    [Parameter(Mandatory = $true)]
    [string]$OutDir,

    [string]$SymbolsDir = ""
)

$ErrorActionPreference = "Stop"

# Normalize architecture casing so archive names always use lowercase amd64/arm64
$Arch = $Arch.ToLowerInvariant()

# Reject path traversal segments in Tag
if ($Tag.Contains("..")) {
    throw "Invalid -Tag '$Tag': must not contain '..'."
}

$ScriptDir = Split-Path -Parent $MyInvocation.MyCommand.Definition
$ProjectRoot = (Resolve-Path -LiteralPath (Join-Path $ScriptDir "..")).Path

function Assert-PathInside {
    param(
        [Parameter(Mandatory = $true)]
        [string]$ChildPath,

        [Parameter(Mandatory = $true)]
        [string]$ParentPath
    )

    $ChildFull = [System.IO.Path]::GetFullPath($ChildPath)
    $ParentFull = [System.IO.Path]::GetFullPath($ParentPath)
    if (-not $ParentFull.EndsWith([System.IO.Path]::DirectorySeparatorChar.ToString())) {
        $ParentFull += [System.IO.Path]::DirectorySeparatorChar
    }
    if (-not $ChildFull.StartsWith($ParentFull, [System.StringComparison]::OrdinalIgnoreCase)) {
        throw "Path '$ChildFull' escapes expected directory '$ParentFull'."
    }
}

function Move-FileAtomic {
    param(
        [Parameter(Mandatory = $true)]
        [string]$Src,

        [Parameter(Mandatory = $true)]
        [string]$Dst
    )

    if ([System.IO.File]::Exists($Dst)) {
        [System.IO.File]::Replace($Src, $Dst, $null)
    } else {
        [System.IO.File]::Move($Src, $Dst)
    }
}

function Assert-PeMachine {
    param(
        [Parameter(Mandatory = $true)]
        [string]$FilePath,

        [Parameter(Mandatory = $true)]
        [string]$ExpectedArch
    )

    $ExpectedMachine = switch ($ExpectedArch) {
        "amd64" { [uint16]0x8664 }
        "arm64" { [uint16]0xAA64 }
        default { throw "Unsupported expected architecture: $ExpectedArch" }
    }

    $Stream = [System.IO.File]::Open($FilePath, [System.IO.FileMode]::Open, [System.IO.FileAccess]::Read, [System.IO.FileShare]::Read)
    $Reader = $null
    try {
        if ($Stream.Length -lt 64) {
            throw "File is too small to be a valid PE binary: $FilePath"
        }
        $Reader = New-Object System.IO.BinaryReader($Stream)
        $Mz0 = $Reader.ReadByte()
        $Mz1 = $Reader.ReadByte()
        if ($Mz0 -ne 0x4D -or $Mz1 -ne 0x5A) {
            throw "Missing MZ DOS header in binary: $FilePath"
        }

        $Stream.Seek(0x3C, [System.IO.SeekOrigin]::Begin) | Out-Null
        $PeOffset = $Reader.ReadUInt32()
        if (([int64]$PeOffset + 26) -gt $Stream.Length) {
            throw "Truncated PE/COFF or optional header in binary: $FilePath"
        }

        $Stream.Seek([int64]$PeOffset, [System.IO.SeekOrigin]::Begin) | Out-Null
        $PeSig = $Reader.ReadBytes(4)
        if ($PeSig[0] -ne 0x50 -or $PeSig[1] -ne 0x45 -or $PeSig[2] -ne 0x00 -or $PeSig[3] -ne 0x00) {
            throw "Missing PE signature in binary: $FilePath"
        }

        $Machine = $Reader.ReadUInt16()
        if ($Machine -ne $ExpectedMachine) {
            throw ("PE machine mismatch for {0}: expected 0x{1:X4} ({2}), got 0x{3:X4}." -f $FilePath, $ExpectedMachine, $ExpectedArch, $Machine)
        }

        # COFF Characteristics is at PeOffset + 22
        $Stream.Seek(([int64]$PeOffset + 22), [System.IO.SeekOrigin]::Begin) | Out-Null
        $Characteristics = $Reader.ReadUInt16()
        if (($Characteristics -band 0x2000) -ne 0) {
            throw "Expected executable PE binary, not a DLL (Characteristics=0x$($Characteristics.ToString('X4'))): $FilePath"
        }

        # Optional Header Magic is at PeOffset + 24 (0x020B = PE32+)
        $OptMagic = $Reader.ReadUInt16()
        if ($OptMagic -ne 0x020B) {
            throw ("Expected PE32+ optional header magic 0x020B for {0}, got 0x{1:X4}." -f $FilePath, $OptMagic)
        }
    } finally {
        if ($null -ne $Reader) {
            $Reader.Dispose()
        }
        $Stream.Dispose()
    }
}

function Assert-RegularNonEmptyFile {
    param(
        [Parameter(Mandatory = $true)]
        [string]$FilePath,

        [Parameter(Mandatory = $true)]
        [string]$Label
    )

    if (-not (Test-Path -LiteralPath $FilePath -PathType Leaf)) {
        throw "Missing required ${Label}: $FilePath"
    }
    $Item = Get-Item -LiteralPath $FilePath -Force
    if (($Item.Attributes -band [System.IO.FileAttributes]::ReparsePoint) -ne 0) {
        throw "Refusing reparse point / symlink for ${Label}: $FilePath"
    }
    if ($Item.Length -le 0) {
        throw "Empty file for ${Label}: $FilePath"
    }
}

# Verify required binaries exist, are regular non-empty files, and match target PE arch
$Binaries = @("rune-server.exe", "rune-client.exe")
foreach ($Bin in $Binaries) {
    $SrcPath = Join-Path $BinDir $Bin
    Assert-RegularNonEmptyFile -FilePath $SrcPath -Label "binary"
    Assert-PeMachine -FilePath $SrcPath -ExpectedArch $Arch
}

# Verify LICENSE and README exist
$LicensePath = Join-Path $ProjectRoot "LICENSE"
Assert-RegularNonEmptyFile -FilePath $LicensePath -Label "LICENSE file"

$ServerReadme = Join-Path $ProjectRoot "packaging\server\README.md"
Assert-RegularNonEmptyFile -FilePath $ServerReadme -Label "README file"

# Copy PDB symbol files if -SymbolsDir is provided (fail if any expected PDB is missing)
if (-not [string]::IsNullOrWhiteSpace($SymbolsDir)) {
    $BinDirResolved = (Resolve-Path -LiteralPath $BinDir).Path
    $SymbolsDirFull = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($SymbolsDir)
    [System.IO.Directory]::CreateDirectory($SymbolsDirFull) | Out-Null
    $SymbolsDirResolved = (Resolve-Path -LiteralPath $SymbolsDirFull).Path
    if ([string]::Equals($BinDirResolved, $SymbolsDirResolved, [System.StringComparison]::OrdinalIgnoreCase)) {
        throw "-SymbolsDir must not resolve to the same directory as -BinDir: $BinDirResolved"
    }
    $PdbFiles = @("rune_server.pdb", "rune_client.pdb")
    foreach ($Pdb in $PdbFiles) {
        $PdbPath = Join-Path $BinDirResolved $Pdb
        Assert-RegularNonEmptyFile -FilePath $PdbPath -Label "PDB symbol file"
        $PdbDstPath = Join-Path $SymbolsDirResolved $Pdb
        $PdbDstItem = Get-Item -LiteralPath $PdbDstPath -Force -ErrorAction SilentlyContinue
        if ($null -ne $PdbDstItem) {
            if (($PdbDstItem.Attributes -band [System.IO.FileAttributes]::ReparsePoint) -ne 0) {
                throw "Refusing to overwrite reparse point / symlink PDB target: $PdbDstPath"
            }
            if ($PdbDstItem.PSIsContainer) {
                throw "Refusing to overwrite directory PDB target: $PdbDstPath"
            }
        }
        Copy-Item -LiteralPath $PdbPath -Destination $PdbDstPath -Force
    }
}

# Ensure output directory exists and resolve its full path
$OutDirFull = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutDir)
[System.IO.Directory]::CreateDirectory($OutDirFull) | Out-Null
$OutDirResolved = (Resolve-Path -LiteralPath $OutDirFull).Path

$BundleName = "Rune-Server-$Tag-windows-$Arch"
$ArchiveName = "$BundleName.zip"
$ArchivePath = Join-Path $OutDirResolved $ArchiveName
$SidecarPath = "$ArchivePath.sha256"
Assert-PathInside -ChildPath $ArchivePath -ParentPath $OutDirResolved

$TempRoot = Join-Path ([System.IO.Path]::GetTempPath()) ("rune-server-pkg-" + [System.Guid]::NewGuid().ToString("N"))
$StageDir = Join-Path $TempRoot $BundleName
Assert-PathInside -ChildPath $StageDir -ParentPath $TempRoot

$TempZipPath = Join-Path $OutDirResolved (".tmp-rune-pkg-" + [System.Guid]::NewGuid().ToString("N") + ".zip")
$TempSidecarPath = Join-Path $OutDirResolved (".tmp-rune-sha256-" + [System.Guid]::NewGuid().ToString("N") + ".sha256")
$FixedTimestamp = [DateTimeOffset]::new(1980, 1, 1, 0, 0, 0, [TimeSpan]::Zero)
$Hash = ""

try {
    [System.IO.Directory]::CreateDirectory($StageDir) | Out-Null

    foreach ($Bin in $Binaries) {
        Copy-Item -LiteralPath (Join-Path $BinDir $Bin) -Destination (Join-Path $StageDir $Bin) -Force
    }

    Copy-Item -LiteralPath $LicensePath -Destination (Join-Path $StageDir "LICENSE") -Force
    Copy-Item -LiteralPath $ServerReadme -Destination (Join-Path $StageDir "README.md") -Force

    Add-Type -AssemblyName System.IO.Compression
    Add-Type -AssemblyName System.IO.Compression.FileSystem

    $StageDirPrefix = [System.IO.Path]::GetFullPath($StageDir)
    if (-not $StageDirPrefix.EndsWith([System.IO.Path]::DirectorySeparatorChar.ToString())) {
        $StageDirPrefix += [System.IO.Path]::DirectorySeparatorChar
    }

    $Zip = [System.IO.Compression.ZipFile]::Open($TempZipPath, [System.IO.Compression.ZipArchiveMode]::Create)
    try {
        $Files = [System.Linq.Enumerable]::OrderBy(
            [System.IO.FileInfo[]](Get-ChildItem -LiteralPath $StageDir -File -Recurse),
            [System.Func[System.IO.FileInfo, string]]{ param($f) $f.FullName.Substring($StageDirPrefix.Length) -replace '\\', '/' },
            [System.StringComparer]::Ordinal
        )
        foreach ($File in $Files) {
            $RelPath = $File.FullName.Substring($StageDirPrefix.Length) -replace '\\', '/'
            $EntryName = "$BundleName/$RelPath"
            $Entry = $Zip.CreateEntry($EntryName, [System.IO.Compression.CompressionLevel]::Optimal)
            $Entry.LastWriteTime = $FixedTimestamp
            $SrcStream = [System.IO.File]::Open($File.FullName, [System.IO.FileMode]::Open, [System.IO.FileAccess]::Read, [System.IO.FileShare]::Read)
            $DstStream = $null
            try {
                $DstStream = $Entry.Open()
                $SrcStream.CopyTo($DstStream)
            } finally {
                if ($null -ne $DstStream) {
                    $DstStream.Dispose()
                }
                $SrcStream.Dispose()
            }
        }
    } finally {
        $Zip.Dispose()
    }

    if (-not (Test-Path -LiteralPath $TempZipPath -PathType Leaf)) {
        throw "Failed to create temporary archive: $TempZipPath"
    }
    if ((Get-Item -LiteralPath $TempZipPath -Force).Length -le 0) {
        throw "Created temporary archive is empty: $TempZipPath"
    }

    $Hash = (Get-FileHash -LiteralPath $TempZipPath -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($Hash -notmatch '^[0-9a-f]{64}$') {
        throw "Invalid SHA-256 digest computed: '$Hash'"
    }

    $Utf8NoBom = New-Object System.Text.UTF8Encoding($false)
    [System.IO.File]::WriteAllText($TempSidecarPath, "$Hash  $ArchiveName`n", $Utf8NoBom)

    foreach ($TargetPath in @($ArchivePath, $SidecarPath)) {
        $TargetItem = Get-Item -LiteralPath $TargetPath -Force -ErrorAction SilentlyContinue
        if ($null -ne $TargetItem) {
            if (($TargetItem.Attributes -band [System.IO.FileAttributes]::ReparsePoint) -ne 0) {
                throw "Refusing to overwrite reparse point / symlink target: $TargetPath"
            }
            if ($TargetItem.PSIsContainer) {
                throw "Refusing to overwrite directory target: $TargetPath"
            }
        }
    }

    Move-FileAtomic -Src $TempZipPath -Dst $ArchivePath
    Move-FileAtomic -Src $TempSidecarPath -Dst $SidecarPath
} finally {
    if (Test-Path -LiteralPath $TempZipPath) {
        Remove-Item -LiteralPath $TempZipPath -Force
    }
    if (Test-Path -LiteralPath $TempSidecarPath) {
        Remove-Item -LiteralPath $TempSidecarPath -Force
    }
    if (Test-Path -LiteralPath $TempRoot) {
        Remove-Item -LiteralPath $TempRoot -Recurse -Force
    }
}

Write-Output "Archive: $ArchivePath"
Write-Output "SHA256:  $Hash"
