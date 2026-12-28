param([string]$Name='SonaLeaf', [string]$CrtDirectory=$env:SONALEAF_CRT_DIR, [switch]$ZipOnly, [switch]$VerifyUpdate)
$ErrorActionPreference='Stop'
if ($VerifyUpdate -and !$ZipOnly) {
    throw 'VerifyUpdate requires ZipOnly.'
}
if ($Name -notmatch '^[a-zA-Z0-9_-]+(?:\.[a-zA-Z0-9_-]+)*$') {throw 'Invalid package name'}
$dir=Join-Path $PSScriptRoot "LocalBuild\$Name"
$desktop=Join-Path $PSScriptRoot 'apps\desktop\target\debug'
# Source the matching app-local x64 release runtime from Visual Studio's Redist folder.
$runtimeFiles = @('msvcp140.dll','msvcp140_1.dll','vcruntime140.dll','vcruntime140_1.dll')
if (!$CrtDirectory) {
    $roots = @($env:ProgramFiles, ${env:ProgramFiles(x86)}) | Where-Object { $_ }
    $candidates = foreach ($base in $roots) {
        Get-ChildItem -Path "$base\Microsoft Visual Studio\*\*\VC\Redist\MSVC\*\x64\Microsoft.VC*.CRT" -Directory -ErrorAction SilentlyContinue
    }
    $CrtDirectory = $candidates | Where-Object { $_.Parent.Parent.Name -match '^\d+\.\d+\.\d+$' } |
        Sort-Object { [version]$_.Parent.Parent.Name } -Descending | Select-Object -First 1 -ExpandProperty FullName
}
if (!$CrtDirectory) { throw 'Missing x64 Visual C++ Redistributable. Specify -CrtDirectory with the Visual Studio Redist x64 CRT directory.' }
$runtimeSources = foreach ($file in $runtimeFiles) {
    $source = Get-Item -LiteralPath (Join-Path $CrtDirectory $file)
    $signature = Get-AuthenticodeSignature -LiteralPath $source.FullName
    if ($signature.Status -ne 'Valid' -or $signature.SignerCertificate.Subject -notmatch 'O=Microsoft Corporation,') {
        throw "Expected Microsoft-signed CRT: $file"
    }
    $source.FullName
}
$files = [ordered]@{
    'SonaLeaf.exe' = "$desktop\desktop-gpui.exe"
    'SonaLeaf-CLI.exe' = "$PSScriptRoot\target\debug\sonaleaf-cli.exe"
    'SonaLeaf-Snapshot.exe' = "$PSScriptRoot\target\debug\sonaleaf-snapshot.exe"
    'DirectML.dll' = "$desktop\DirectML.dll"
    'LICENSE' = "$PSScriptRoot\LICENSE"
    'LICENSING.md' = "$PSScriptRoot\LICENSING.md"
    'SonaLeaf.md' = "$PSScriptRoot\SonaLeaf.md"
}
foreach ($source in $runtimeSources) { $files[[IO.Path]::GetFileName($source)] = $source }
foreach ($source in $files.Values) {
    if (!(Test-Path -LiteralPath $source -PathType Leaf)) { throw "Missing input: $source" }
}
$scratch=New-Item -ItemType Directory -Force "$PSScriptRoot\LocalBuild\Temp"
$env:TEMP=$scratch.FullName
$env:TMP=$scratch.FullName
# An update can be built while the user is running SonaLeaf. Never copy into the live
# directory in this mode and publish the new file only once compression succeeds.
if ($ZipOnly) {
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $pending = Join-Path $scratch.FullName ([guid]::NewGuid().ToString() + '.zip')
    try {
        $zip = [IO.Compression.ZipFile]::Open($pending, [IO.Compression.ZipArchiveMode]::Create)
        try {
            foreach ($entry in $files.GetEnumerator()) {
                [IO.Compression.ZipFileExtensions]::CreateEntryFromFile(
                    $zip, $entry.Value, $entry.Key, [IO.Compression.CompressionLevel]::Fastest
                ) | Out-Null
            }
        } finally { $zip.Dispose() }
        if ($VerifyUpdate) {
            # Verify the actual proposed archive before replacing an older, working update.
            $inputs = foreach ($entry in $files.GetEnumerator()) { "$($entry.Key)=$($entry.Value)" }
            python -X utf8 "$PSScriptRoot\Test-SonaLeaf.py" --zip $pending @inputs
            if ($LASTEXITCODE -ne 0) { throw 'Portable ZIP validation failed. Existing update retained.' }
        }
        if ([IO.File]::Exists("$dir.zip")) {
            # PowerShell otherwise converts $null to an invalid empty backup path.
            [IO.File]::Replace($pending, "$dir.zip", [System.Management.Automation.Language.NullString]::Value)
        } else {
            [IO.File]::Move($pending, "$dir.zip")
        }
    } finally {
        if (Test-Path -LiteralPath $pending -PathType Leaf) { Remove-Item -LiteralPath $pending }
    }
    return
}
New-Item -ItemType Directory -Force $dir | Out-Null
foreach ($entry in $files.GetEnumerator()) {
    Copy-Item -LiteralPath $entry.Value -Destination (Join-Path $dir $entry.Key)
}
Compress-Archive -LiteralPath ($files.Keys | ForEach-Object {Join-Path $dir $_}) -DestinationPath "$dir.zip" -Force -CompressionLevel Fastest

if ($Name -eq "SonaLeaf") {
    $shortcut=(New-Object -ComObject WScript.Shell).CreateShortcut("$PSScriptRoot\LocalBuild\SonaLeaf.lnk")
    $shortcut.TargetPath="$dir\SonaLeaf.exe"
    $shortcut.WorkingDirectory=$dir
    $shortcut.Arguments=''
    $shortcut.IconLocation="$dir\SonaLeaf.exe,0"
    $shortcut.Save()
}
