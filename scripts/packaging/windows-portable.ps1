#Requires -Version 7.0
[CmdletBinding()]
param(
    [string] $OutputDirectory = (Join-Path $PSScriptRoot '../../dist'),
    [ValidatePattern('^[0-9A-Fa-f]{40}$')]
    [string] $SigningThumbprint,
    [uri] $TimestampServer = 'https://timestamp.digicert.com',
    [string] $SignTool = 'signtool.exe'
)

$ErrorActionPreference = 'Stop'
$root = (Resolve-Path (Join-Path $PSScriptRoot '../..')).Path
$destination = [IO.Path]::GetFullPath($OutputDirectory)
$scannerCommit = 'cd0294aa969257803b372d51f918d3e2fec86502'
$scannerTag = 'token-monitor-cd0294aa'
$scannerHash = '0d04c11f7cef1871675a4710372a3c5a0007a6bd1beb2ea172832367732d1bc0'

if ($PSBoundParameters.ContainsKey('SigningThumbprint')) {
    if ([string]::IsNullOrWhiteSpace($SigningThumbprint)) { throw 'Supply the publisher certificate thumbprint.' }
    if (!$TimestampServer.IsAbsoluteUri -or $TimestampServer.Scheme -ne 'https') {
        throw 'Use an HTTPS timestamp server when signing.'
    }
    $signer = Get-Command $SignTool -CommandType Application -ErrorAction Stop
}

Push-Location $root
try {
    $hostInfo = rustc -vV
    if ($LASTEXITCODE -ne 0 -or $hostInfo -notcontains 'host: x86_64-pc-windows-msvc') {
        throw 'Use the x86_64-pc-windows-msvc Rust toolchain to package this preview.'
    }
    $metadata = cargo metadata --locked --format-version 1 --no-deps | ConvertFrom-Json
    if ($LASTEXITCODE -ne 0) { throw 'Cargo metadata failed.' }
    $version = ($metadata.packages | Where-Object name -eq 'token-monitor-rust').version
    if (!$version) { throw 'Desktop package version missing.' }
    $suffix = if ($SigningThumbprint) { '-signed' } else { '' }
    $name = "token-monitor-rust-v$version$suffix-windows-x64"
    # Cargo reports the executable path even for a cached build or custom target directory.
    $messages = cargo build --locked --release --bin token-monitor-rust --message-format=json-render-diagnostics
    if ($LASTEXITCODE -ne 0) { throw 'Cargo release build failed.' }
    $artifact = $messages | ConvertFrom-Json | Where-Object {
        $_.reason -eq 'compiler-artifact' -and $_.target.name -eq 'token-monitor-rust' -and $_.executable
    } | Select-Object -Last 1
    if (!$artifact) { throw 'Cargo did not report the desktop executable.' }

    # Cargo config can select a different target from rustc's host.
    $reader = [IO.BinaryReader]::new([IO.File]::OpenRead($artifact.executable))
    try {
        $reader.BaseStream.Position = 0x3c
        $reader.BaseStream.Position = $reader.ReadInt32()
        if ($reader.ReadUInt32() -ne 0x4550 -or $reader.ReadUInt16() -ne 0x8664) {
            throw 'Cargo produced a binary other than Windows x64.'
        }
    } finally {
        $reader.Dispose()
    }

    $tempRoot = [IO.Path]::GetFullPath([IO.Path]::GetTempPath())
    $work = (New-Item -Type Directory (Join-Path $tempRoot ([guid]::NewGuid().ToString()))).FullName
    $stage = New-Item -Type Directory (Join-Path $work 'package')
    $licenses = New-Item -Type Directory (Join-Path $stage 'licenses')
    Copy-Item -LiteralPath $artifact.executable -Destination (Join-Path $stage 'token-monitor-rust.exe')
    Copy-Item -LiteralPath 'docs/WINDOWS_PORTABLE.md' -Destination (Join-Path $stage 'README.md')
    Copy-Item -LiteralPath 'LICENSE' -Destination $stage

    $scanner = Join-Path $stage 'tokscale.exe'
    Invoke-WebRequest "https://github.com/Javis603/tokscale/releases/download/$scannerTag/tokscale-win32-x64.exe" -OutFile $scanner
    if ((Get-FileHash -LiteralPath $scanner).Hash -ne $scannerHash) { throw 'Tokscale SHA-256 mismatch.' }
    # Git checks every file against the commit. The scripts for macOS and Linux do the same.
    $source = Join-Path $work "tokscale-$scannerCommit"
    $git = @('-c', 'core.autocrlf=false', '-c', 'core.longpaths=true', '-C', $source)
    git init --quiet $source
    git @git fetch --quiet --depth 1 https://github.com/Javis603/tokscale $scannerCommit
    git @git checkout --quiet $scannerCommit
    if ($LASTEXITCODE -ne 0) { throw 'The Tokscale source could not be fetched.' }
    Copy-Item -LiteralPath (Join-Path $source 'LICENSE') -Destination (Join-Path $licenses 'Tokscale-LICENSE.txt')
    $notices = Join-Path $stage 'THIRD-PARTY-NOTICES.txt'
    python scripts/windows_notices.py --output $notices --scanner-source $source
    if ($LASTEXITCODE -ne 0 -or !(Test-Path -LiteralPath $notices -PathType Leaf)) { throw 'Notice generation failed.' }

    if ($SigningThumbprint) {
        foreach ($binary in (Join-Path $stage 'token-monitor-rust.exe'), $scanner) {
            & $signer.Source sign /sha1 $SigningThumbprint /fd SHA256 /tr $TimestampServer.AbsoluteUri /td SHA256 $binary
            if ($LASTEXITCODE -ne 0) { throw 'Authenticode signing failed.' }
            & $signer.Source verify /pa /all /tw $binary
            if ($LASTEXITCODE -ne 0) { throw 'Authenticode verification failed.' }
            $signature = Get-AuthenticodeSignature -LiteralPath $binary
            if ($signature.Status -ne 'Valid' -or $signature.SignerCertificate.Thumbprint -ne $SigningThumbprint -or !$signature.TimeStamperCertificate) {
                throw 'The binary did not retain the requested publisher signature and timestamp.'
            }
        }
    }

    $archive = Join-Path $work "$name.zip"
    [IO.Compression.ZipFile]::CreateFromDirectory($stage.FullName, $archive)
    $checksum = (Get-FileHash -LiteralPath $archive).Hash.ToLowerInvariant()
    Set-Content -LiteralPath "$archive.sha256" -Value "$checksum  $name.zip" -Encoding ascii
    New-Item -Type Directory -Force $destination | Out-Null
    Copy-Item -LiteralPath $archive,"$archive.sha256" -Destination $destination -Force
    Write-Host "Created $destination/$name.zip (SHA-256 $checksum)"
}
finally {
    Pop-Location
    if ($work -and ([IO.Directory]::GetParent($work).FullName -eq $tempRoot.TrimEnd('\', '/'))) {
        Remove-Item -LiteralPath $work -Recurse -Force
    }
}
