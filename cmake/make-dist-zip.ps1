# Creates a zip archive of a staging directory with forward-slash entry
# names, as required by the zip specification (APPNOTE 4.4.17.1).
# Compress-Archive and System.IO.Compression.ZipFile.CreateFromDirectory
# emit backslashes on Windows, which breaks unzip/7z on Linux/macOS.
#
#   powershell -NoProfile -File make-dist-zip.ps1 -StageDir <dir> -Archive <file.zip>
#
# The archive contains a single top-level folder named after StageDir.

param(
    [Parameter(Mandatory = $true)][string]$StageDir,
    [Parameter(Mandatory = $true)][string]$Archive
)

$ErrorActionPreference = 'Stop'

if (Test-Path -LiteralPath $Archive) {
    Remove-Item -LiteralPath $Archive -Force
}

Add-Type -AssemblyName System.IO.Compression
Add-Type -AssemblyName System.IO.Compression.FileSystem

# NB: Split-Path -LiteralPath ... -Leaf is ambiguous in PowerShell 7
# (LiteralPath and Leaf live in different parameter sets) — use .NET.
$rootName = [System.IO.Path]::GetFileName(
    $StageDir.TrimEnd('\', '/'))
$stageFull = (Resolve-Path -LiteralPath $StageDir).Path

$zip = [System.IO.Compression.ZipFile]::Open(
    $Archive, [System.IO.Compression.ZipArchiveMode]::Create)
try {
    Get-ChildItem -LiteralPath $stageFull -Recurse -File | ForEach-Object {
        $rel = $_.FullName.Substring($stageFull.Length).TrimStart('\', '/') `
            -replace '\\', '/'
        $entryName = "$rootName/$rel"
        [System.IO.Compression.ZipFileExtensions]::CreateEntryFromFile(
            $zip, $_.FullName, $entryName) | Out-Null
    }
} finally {
    $zip.Dispose()
}
