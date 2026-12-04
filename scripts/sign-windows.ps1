<#
.SYNOPSIS
  Authenticode-signs one file of a Docura PDF release build. Tauri calls it
  as `bundle.windows.signCommand` for every file it wants to sign (see
  apps/desktop-tauri/src-tauri/tauri.signing.conf.json, README "Code
  signing"); it is not meant to be run by hand.

.DESCRIPTION
  Signs only Docura's own binaries:
    - desktop-tauri.exe            the app (after Tauri patched the bundle type)
    - nst*.tmp in %TEMP%           the NSIS uninstaller, handed over by
                                   makensis' !uninstfinalize before it is
                                   packed into the setup (uninstall.exe)
    - *_x64-setup.exe              the setup
  DLLs are left alone: with signing on, Tauri also offers the bundled
  resources (pdfium.dll) and the NSIS plugins (System.dll, nsDialogs.dll,
  nsis_tauri_utils.dll, ...), which are third-party files. Any other file
  stops the build, so nothing new gets signed (or skipped) unnoticed.

  Environment:
    DOCURA_SIGN_THUMBPRINT       SHA-1 thumbprint of the code-signing
                                 certificate in Cert:\CurrentUser\My (required)
    DOCURA_SIGN_TIMESTAMP_URL    RFC 3161 timestamp server
                                 (default http://time.certum.pl)
    TAURI_WINDOWS_SIGNTOOL_PATH  signtool.exe (default: newest Windows SDK)

  The private key never passes through this script: signtool asks the
  certificate's key provider (e.g. Certum SimplySign Desktop, which must be
  logged in). If signtool does not finish within the timeout, typically
  because the provider shows a login or PIN prompt, it is stopped and the
  build fails.

  Every decision (signed, skipped, failed) is appended to
  target/sign-windows.log: Tauri shows a failing signing command only as
  "failed to run powershell.exe" and its output only with --verbose.
#>
param(
    [Parameter(Mandatory = $true, Position = 0)][string]$Path
)

$ErrorActionPreference = 'Stop'
# Tauri may be started from PowerShell 7 or Git Bash; their PSModulePath
# breaks module autoloading in Windows PowerShell. Use its own default.
if ($PSVersionTable.PSEdition -ne 'Core') {
    $env:PSModulePath = [Environment]::GetEnvironmentVariable('PSModulePath', 'Machine')
}

$TimeoutSeconds = 180
$Attempts = 3

$LogFile = [IO.Path]::Combine([IO.Path]::GetDirectoryName($PSScriptRoot), 'target', 'sign-windows.log')

function Log([string]$Message) {
    "sign-windows: $Message"
    try {
        [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($LogFile))
        [IO.File]::AppendAllText($LogFile, ('{0:yyyy-MM-dd HH:mm:ss} {1}{2}' -f [DateTime]::Now, $Message, [Environment]::NewLine))
    } catch { }
}

function Fail([string]$Message) {
    [Console]::Error.WriteLine("sign-windows: $Message")
    [void](Log "FAILED: $Message")
    exit 1
}

function Find-SignTool {
    if ($env:TAURI_WINDOWS_SIGNTOOL_PATH) {
        if (-not [IO.File]::Exists($env:TAURI_WINDOWS_SIGNTOOL_PATH)) {
            Fail "TAURI_WINDOWS_SIGNTOOL_PATH does not exist: $env:TAURI_WINDOWS_SIGNTOOL_PATH"
        }
        return $env:TAURI_WINDOWS_SIGNTOOL_PATH
    }
    # Newest Windows SDK first, like Tauri itself.
    $bin = [IO.Path]::Combine(${env:ProgramFiles(x86)}, 'Windows Kits\10\bin')
    $best = $null; $bestVersion = $null
    if ([IO.Directory]::Exists($bin)) {
        foreach ($dir in [IO.Directory]::GetDirectories($bin, '10.*')) {
            $exe = [IO.Path]::Combine($dir, 'x64\signtool.exe')
            $version = $null
            if ([IO.File]::Exists($exe) -and [version]::TryParse([IO.Path]::GetFileName($dir), [ref]$version)) {
                if ($null -eq $bestVersion -or $version -gt $bestVersion) { $best = $exe; $bestVersion = $version }
            }
        }
    }
    if (-not $best) { Fail 'signtool.exe not found (install the Windows SDK or set TAURI_WINDOWS_SIGNTOOL_PATH)' }
    return $best
}

function Invoke-SignTool([string]$Exe, [string[]]$ToolArgs) {
    $psi = [Diagnostics.ProcessStartInfo]::new()
    $psi.FileName = $Exe
    $psi.Arguments = (@($ToolArgs | ForEach-Object { '"' + $_ + '"' })) -join ' '
    $psi.UseShellExecute = $false
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.CreateNoWindow = $true
    $p = [Diagnostics.Process]::Start($psi)
    $out = $p.StandardOutput.ReadToEndAsync()
    $err = $p.StandardError.ReadToEndAsync()
    if (-not $p.WaitForExit($TimeoutSeconds * 1000)) {
        try { $p.Kill() } catch { }
        Fail "signtool did not finish within $TimeoutSeconds s and was stopped. Is the signing service logged in (no login or PIN prompt open)?"
    }
    [pscustomobject]@{ Code = $p.ExitCode; Text = ($out.Result + $err.Result).Trim() }
}

if (-not [IO.File]::Exists($Path)) { Fail "file not found: $Path" }
$full = [IO.Path]::GetFullPath($Path)
$name = [IO.Path]::GetFileName($full)

if ($name -ieq 'desktop-tauri.exe') {
    $kind = 'app'
} elseif ($name -like '*_x64-setup.exe') {
    $kind = 'setup'
} elseif ($name -match '^nst[0-9A-Fa-f]{1,4}\.tmp$') {
    # makensis writes the uninstaller to GetTempFileName(%TEMP%, "nst").
    $kind = 'uninstaller'
} elseif ([IO.Path]::GetExtension($name) -ieq '.dll') {
    Log "not signing third-party $full"
    exit 0
} else {
    Fail "refusing to sign unexpected file $full (add it to scripts/sign-windows.ps1 if it is Docura's own binary)"
}

$head = [byte[]]::new(2)
$fs = [IO.File]::OpenRead($full)
try { [void]$fs.Read($head, 0, 2) } finally { $fs.Dispose() }
if ($head[0] -ne 0x4D -or $head[1] -ne 0x5A) { Fail "$full is not a PE file" }

$thumb = ($env:DOCURA_SIGN_THUMBPRINT -replace '\s', '').ToUpperInvariant()
if (-not $thumb) { Fail 'DOCURA_SIGN_THUMBPRINT is not set' }
$timestampUrl = if ($env:DOCURA_SIGN_TIMESTAMP_URL) { $env:DOCURA_SIGN_TIMESTAMP_URL } else { 'http://time.certum.pl' }

# The certificate must be in the user's store with a usable key reference;
# a cloud-key provider removes or disables it when it is logged out.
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

$signtool = Find-SignTool
$signArgs = @('sign', '/sha1', $thumb, '/fd', 'sha256', '/tr', $timestampUrl, '/td', 'sha256', '/d', 'Docura PDF', $full)
for ($i = 1; ; $i++) {
    $r = Invoke-SignTool $signtool $signArgs
    if ($r.Code -eq 0) { break }
    # Timestamp servers fail now and then; a key problem fails every time.
    if ($i -ge $Attempts) { Fail "signtool sign failed for $name (exit $($r.Code)):`n$($r.Text)" }
    Log "attempt $i for $name failed (exit $($r.Code)), retrying: $($r.Text)"
    [Threading.Thread]::Sleep(10000)
}

$v = Invoke-SignTool $signtool @('verify', '/pa', '/v', $full)
if ($v.Code -ne 0) { Fail "signtool verify failed for $name (exit $($v.Code)):`n$($v.Text)" }
if ($v.Text -notmatch "SHA1 hash: $thumb") { Fail "$name is not signed with $thumb" }
if ($v.Text -notmatch 'The signature is timestamped') { Fail "$name has no timestamp" }
Log "signed $kind $full (certificate $thumb, timestamp $timestampUrl)"
exit 0
