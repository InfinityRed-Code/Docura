<#
.SYNOPSIS
  Builds the printer driver package "Docura PDF Driver" (issue #31): copies
  INF, manifest and PPD from apps/desktop-tauri/src-tauri/printer-driver,
  makes the catalog docurapdf.cat and, with DOCURA_SIGN_THUMBPRINT set,
  signs it.

.DESCRIPTION
  The package has no code of its own (see docurapdf.inf). Windows installs
  a driver package only with a catalog that lists the hash of every file;
  for a silent install the catalog must be signed by a publisher the
  machine trusts (docs/printer-driver.md).

  Output (default target\printer-driver): docurapdf.inf,
  DocuraPDF-manifest.ini, DocuraPDF.gpd, DocuraPDF-pipelineconfig.xml,
  docurapdf.cat. The installer
  bundles that directory (nsis/hooks.nsi).

  Without DOCURA_SIGN_THUMBPRINT the catalog stays unsigned: fine for
  development, the setup then keeps the printer on the class driver
  (Letter/A4) and says so in printer-setup.log.

  Environment (same convention as scripts/sign-windows.ps1):
    DOCURA_SIGN_THUMBPRINT       SHA-1 thumbprint of the code-signing
                                 certificate in Cert:\CurrentUser\My
    DOCURA_SIGN_TIMESTAMP_URL    RFC 3161 timestamp server
                                 (default http://time.certum.pl)
    TAURI_WINDOWS_SIGNTOOL_PATH  signtool.exe (default: newest Windows SDK)
  makecat.exe comes from the same Windows SDK directory as signtool.exe.

  The private key never passes through this script: signtool asks the
  certificate's key provider (e.g. SimplySign Desktop, which must be logged
  in). If signtool does not finish within the timeout, typically because
  the provider shows a login or PIN prompt, it is stopped and the build
  fails.

  Keep this file ASCII-only (Windows PowerShell 5.1).
#>
param(
    [string] $OutDir = '',
    [string] $SourceDir = '',
    # Another package (e.g. the XPS prototype for #50): its files and catalog.
    [string[]] $Files = @('docurapdf.inf', 'DocuraPDF-manifest.ini', 'DocuraPDF.gpd', 'DocuraPDF-pipelineconfig.xml'),
    [string] $Catalog = 'docurapdf.cat',
    # Skip the plain-ASCII check (experiments with UTF-16 GPD files, #50).
    [switch] $AnyEncoding
)

$ErrorActionPreference = 'Stop'
if ($PSVersionTable.PSEdition -ne 'Core') {
    $env:PSModulePath = [Environment]::GetEnvironmentVariable('PSModulePath', 'Machine')
}

$Repo = Split-Path -Parent $PSScriptRoot
if (-not $SourceDir) { $SourceDir = Join-Path $Repo 'apps\desktop-tauri\src-tauri\printer-driver' }
if (-not $OutDir) { $OutDir = Join-Path $Repo 'target\printer-driver' }
$TimeoutSeconds = 180
$Attempts = 3

function Fail([string] $Message) {
    [Console]::Error.WriteLine("build-printer-driver: $Message")
    exit 1
}

function Find-SdkTool([string] $Name) {
    if ($env:TAURI_WINDOWS_SIGNTOOL_PATH) {
        $exe = Join-Path (Split-Path $env:TAURI_WINDOWS_SIGNTOOL_PATH) $Name
        if ([IO.File]::Exists($exe)) { return $exe }
        Fail "$Name not found next to TAURI_WINDOWS_SIGNTOOL_PATH ($exe)"
    }
    $bin = [IO.Path]::Combine(${env:ProgramFiles(x86)}, 'Windows Kits\10\bin')
    $best = $null; $bestVersion = $null
    if ([IO.Directory]::Exists($bin)) {
        foreach ($dir in [IO.Directory]::GetDirectories($bin, '10.*')) {
            $exe = [IO.Path]::Combine($dir, 'x64', $Name)
            $version = $null
            if ([IO.File]::Exists($exe) -and [version]::TryParse([IO.Path]::GetFileName($dir), [ref]$version)) {
                if ($null -eq $bestVersion -or $version -gt $bestVersion) { $best = $exe; $bestVersion = $version }
            }
        }
    }
    if (-not $best) { Fail "$Name not found (install the Windows SDK or set TAURI_WINDOWS_SIGNTOOL_PATH)" }
    return $best
}

function Invoke-Tool([string] $Exe, [string[]] $ToolArgs, [string] $WorkDir) {
    $psi = [Diagnostics.ProcessStartInfo]::new()
    $psi.FileName = $Exe
    $psi.Arguments = (@($ToolArgs | ForEach-Object { '"' + $_ + '"' })) -join ' '
    $psi.UseShellExecute = $false
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.CreateNoWindow = $true
    if ($WorkDir) { $psi.WorkingDirectory = $WorkDir }
    $p = [Diagnostics.Process]::Start($psi)
    $out = $p.StandardOutput.ReadToEndAsync()
    $err = $p.StandardError.ReadToEndAsync()
    if (-not $p.WaitForExit($TimeoutSeconds * 1000)) {
        try { $p.Kill() } catch { }
        Fail "$([IO.Path]::GetFileName($Exe)) did not finish within $TimeoutSeconds s and was stopped. Is the signing service logged in (no login or PIN prompt open)?"
    }
    [pscustomobject]@{ Code = $p.ExitCode; Text = ($out.Result + $err.Result).Trim() }
}

# ---------------------------------------------------------------- package
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$OutDir = (Resolve-Path $OutDir).Path
$CdfName = [IO.Path]::ChangeExtension($Catalog, '.cdf')
foreach ($f in $Files + @($Catalog, $CdfName)) {
    $p = Join-Path $OutDir $f
    if (Test-Path -LiteralPath $p) { Remove-Item -LiteralPath $p -Force }
}
foreach ($f in $Files) {
    $src = Join-Path $SourceDir $f
    if (-not (Test-Path -LiteralPath $src)) { Fail "missing $src" }
    $bytes = [IO.File]::ReadAllBytes($src)
    if (-not $AnyEncoding) { foreach ($b in $bytes) { if ($b -gt 0x7E -or ($b -lt 0x20 -and $b -ne 9 -and $b -ne 10 -and $b -ne 13)) { Fail "$f is not plain ASCII" } } }
    Copy-Item -LiteralPath $src -Destination (Join-Path $OutDir $f)
}

# ---------------------------------------------------------------- catalog
# What Inf2Cat (WDK) would write for this package: one SHA-256 member per
# file and the OS attribute for Windows 10 and later.
$cdf = @(
    '[CatalogHeader]'
    "Name=$Catalog"
    "ResultDir=$OutDir"
    'PublicVersion=0x0000001'
    'CatalogVersion=2'
    'HashAlgorithms=SHA256'
    'EncodingType=0x00010001'
    'CATATTR1=0x10010001:OSAttr:2:10.0'
    ''
    '[CatalogFiles]'
)
foreach ($f in $Files) {
    $cdf += "<hash>$f=$(Join-Path $OutDir $f)"
    $cdf += "<hash>$($f)ATTR1=0x10010001:File:$f"
}
$cdfPath = Join-Path $OutDir $CdfName
[IO.File]::WriteAllLines($cdfPath, [string[]] $cdf, [Text.Encoding]::ASCII)

$makecat = Find-SdkTool 'makecat.exe'
$r = Invoke-Tool $makecat @('-v', $cdfPath) $OutDir
$catPath = Join-Path $OutDir $Catalog
if ($r.Code -ne 0 -or -not (Test-Path -LiteralPath $catPath)) { Fail "makecat failed (exit $($r.Code)):`n$($r.Text)" }
Remove-Item -LiteralPath $cdfPath -Force
"build-printer-driver: catalog $catPath ($($Files.Count) files)"

# ---------------------------------------------------------------- signing
$thumb = ($env:DOCURA_SIGN_THUMBPRINT -replace '\s', '').ToUpperInvariant()
if (-not $thumb) {
    "build-printer-driver: DOCURA_SIGN_THUMBPRINT not set, catalog left UNSIGNED (the setup will keep the class driver, Letter/A4)"
    exit 0
}
$timestampUrl = if ($env:DOCURA_SIGN_TIMESTAMP_URL) { $env:DOCURA_SIGN_TIMESTAMP_URL } else { 'http://time.certum.pl' }

# The setup installs the package only if its signer is one of these.
$setup = Get-Content -LiteralPath (Join-Path $Repo 'apps\desktop-tauri\src-tauri\nsis\printer-setup.ps1') -Raw
$m = [regex]::Match($setup, '(?m)^\$TrustedSigners = @\(([^)]*)\)')
if (-not $m.Success) { Fail 'printer-setup.ps1 has no $TrustedSigners list' }
$allowed = @([regex]::Matches($m.Groups[1].Value, '[0-9A-Fa-f]{40}') | ForEach-Object { $_.Value.ToUpperInvariant() })
if ($allowed -notcontains $thumb) { Fail "certificate $thumb is not in `$TrustedSigners of nsis/printer-setup.ps1: the setup would refuse the package. Add it there (certificate renewed?)." }

$store = [Security.Cryptography.X509Certificates.X509Store]::new('My', 'CurrentUser')
$store.Open('ReadOnly')
try {
    $cert = $null
    foreach ($c in $store.Certificates) { if ($c.Thumbprint -eq $thumb) { $cert = $c; break } }
    if (-not $cert) { Fail "certificate $thumb not found in Cert:\CurrentUser\My. Log in to the signing service (e.g. SimplySign Desktop) and build again." }
    if (-not $cert.HasPrivateKey) { Fail "certificate $thumb has no private key reference. Log in to the signing service and build again." }
    $codeSigning = $false
    foreach ($ext in $cert.Extensions) {
        if ($ext -is [Security.Cryptography.X509Certificates.X509EnhancedKeyUsageExtension]) {
            foreach ($eku in $ext.EnhancedKeyUsages) { if ($eku.Value -eq '1.3.6.1.5.5.7.3.3') { $codeSigning = $true } }
        }
    }
    if (-not $codeSigning) { Fail "certificate $thumb is not a code-signing certificate" }
    if ($cert.NotAfter -lt [DateTime]::Now) { Fail "certificate $thumb expired on $($cert.NotAfter)" }
} finally {
    $store.Close()
}

$signtool = Find-SdkTool 'signtool.exe'
$signArgs = @('sign', '/sha1', $thumb, '/fd', 'sha256', '/tr', $timestampUrl, '/td', 'sha256', '/d', 'Docura PDF printer driver', $catPath)
for ($i = 1; ; $i++) {
    $r = Invoke-Tool $signtool $signArgs
    if ($r.Code -eq 0) { break }
    if ($i -ge $Attempts) { Fail "signtool sign failed (exit $($r.Code)):`n$($r.Text)" }
    "build-printer-driver: attempt $i failed (exit $($r.Code)), retrying: $($r.Text)"
    [Threading.Thread]::Sleep(10000)
}

$v = Invoke-Tool $signtool @('verify', '/pa', '/v', $catPath)
if ($v.Code -ne 0) { Fail "signtool verify failed for $Catalog (exit $($v.Code)):`n$($v.Text)" }
if ($v.Text -notmatch "SHA1 hash: $thumb") { Fail "$Catalog is not signed with $thumb" }
if ($v.Text -notmatch 'The signature is timestamped') { Fail "$Catalog has no timestamp" }
# Every file of the package must be covered by the signed catalog.
foreach ($f in $Files) {
    $m = Invoke-Tool $signtool @('verify', '/pa', '/c', $catPath, (Join-Path $OutDir $f))
    if ($m.Code -ne 0) { Fail "$f is not covered by $Catalog (exit $($m.Code)):`n$($m.Text)" }
}
"build-printer-driver: signed $Catalog (certificate $thumb, timestamp $timestampUrl); all $($Files.Count) files verified against it"
exit 0
