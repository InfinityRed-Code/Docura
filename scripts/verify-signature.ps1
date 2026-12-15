<#
.SYNOPSIS
  Fails unless a Docura PDF setup is a signed release build.

.DESCRIPTION
  Checks the setup and, unpacked with 7-Zip, the app (desktop-tauri.exe)
  and the uninstaller (uninstall.exe): each must carry a valid Authenticode
  signature with a timestamp. With -Thumbprint (default:
  DOCURA_SIGN_THUMBPRINT) the signing certificate must be that one, and no
  other file in the setup (pdfium.dll, Tesseract, NSIS plugins) may be
  signed with it: those are third-party files and ship as they are.

  Part of `mise run release`; by hand:
    powershell -ExecutionPolicy Bypass -File scripts/verify-signature.ps1 [-Setup <path>]

  Without -Setup it checks the newest target/release/bundle/nsis/*_x64-setup.exe.
#>
param(
    [string] $Setup,
    [string] $Thumbprint = $env:DOCURA_SIGN_THUMBPRINT
)

$ErrorActionPreference = 'Stop'
# Started from PowerShell 7 or Git Bash, Windows PowerShell inherits a
# PSModulePath that breaks module autoloading (Get-AuthenticodeSignature).
if ($PSVersionTable.PSEdition -ne 'Core') {
    $env:PSModulePath = [Environment]::GetEnvironmentVariable('PSModulePath', 'Machine')
}

$repo = Split-Path -Parent $PSScriptRoot
if (-not $Setup) {
    $dir = Join-Path $repo 'target\release\bundle\nsis'
    $Setup = Get-ChildItem -LiteralPath $dir -Filter '*_x64-setup.exe' -ErrorAction SilentlyContinue |
        Sort-Object LastWriteTime -Descending | Select-Object -First 1 -ExpandProperty FullName
    if (-not $Setup) { throw "no *_x64-setup.exe in $dir (build first: mise run build)" }
}
$Setup = (Resolve-Path -LiteralPath $Setup).Path
$Thumbprint = ($Thumbprint -replace '\s', '').ToUpperInvariant()

function Find-SevenZip {
    $cmd = Get-Command 7z.exe -ErrorAction SilentlyContinue
    if ($cmd) { return $cmd.Source }
    foreach ($base in @($env:ProgramFiles, ${env:ProgramFiles(x86)})) {
        if ($base -and (Test-Path (Join-Path $base '7-Zip\7z.exe'))) { return (Join-Path $base '7-Zip\7z.exe') }
    }
    throw '7-Zip not found (needed to unpack the setup). Install it, e.g. winget install 7zip.7zip'
}

$failures = New-Object System.Collections.Generic.List[string]

function Test-OwnSignature([string] $Label, [string] $File) {
    if (-not (Test-Path -LiteralPath $File)) { $failures.Add("${Label}: missing"); return }
    $sig = Get-AuthenticodeSignature -LiteralPath $File
    $signer = $sig.SignerCertificate
    if ($sig.Status -eq 'NotSigned') {
        $failures.Add("${Label}: not signed")
    } elseif ($sig.Status -ne 'Valid') {
        $failures.Add("${Label}: signature $($sig.Status) ($($sig.StatusMessage))")
    } elseif ($Thumbprint -and $signer.Thumbprint -ne $Thumbprint) {
        $failures.Add("${Label}: signed by $($signer.Subject) ($($signer.Thumbprint)), expected $Thumbprint")
    } elseif (-not $sig.TimeStamperCertificate) {
        $failures.Add("${Label}: signature has no timestamp (it would expire with the certificate)")
    } else {
        Write-Host ("ok: {0} signed by {1} ({2}), timestamp by {3}" -f $Label, $signer.GetNameInfo('SimpleName', $false),
            $signer.Thumbprint, $sig.TimeStamperCertificate.GetNameInfo('SimpleName', $false))
    }
}

Test-OwnSignature 'setup' $Setup

$tmp = Join-Path ([IO.Path]::GetTempPath()) ('docura-verify-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $tmp | Out-Null
try {
    $sevenZip = Find-SevenZip
    & $sevenZip x -y -bso0 -bsp0 "-o$tmp" $Setup | Out-Null
    if ($LASTEXITCODE -ne 0) { throw "7-Zip failed to unpack $Setup (exit $LASTEXITCODE)" }

    Test-OwnSignature 'app (desktop-tauri.exe)' (Join-Path $tmp 'desktop-tauri.exe')
    $uninstaller = Join-Path $tmp 'uninstall.exe'
    if (Test-Path -LiteralPath $uninstaller) {
        Test-OwnSignature 'uninstaller (uninstall.exe)' $uninstaller
    } else {
        # 7-Zip 25 no longer unpacks the uninstaller NSIS writes at install
        # time. makensis stops the build when signing it fails (installer.nsi,
        # !uninstfinalize ... = 0), so the setup being built at all means it
        # was signed; sign-windows.log names that signing. Check the
        # installed uninstall.exe after a test install as well.
        $log = Join-Path $repo 'target\sign-windows.log'
        $built = (Get-Item -LiteralPath $Setup).LastWriteTime
        $signed = if (Test-Path -LiteralPath $log) {
            Get-Content -LiteralPath $log | Where-Object { $_ -match '^(\S+ \S+) signed uninstaller .*certificate (\w+)' } |
                Where-Object { [datetime]$Matches[1] -le $built -and [datetime]$Matches[1] -ge $built.AddMinutes(-30) -and (-not $Thumbprint -or $Matches[2] -eq $Thumbprint) }
        }
        if ($signed) { Write-Host "ok: uninstaller (not unpacked by this 7-Zip) signed during this build: $(@($signed)[-1])" }
        else { $failures.Add('uninstaller (uninstall.exe): not in the unpacked setup and no signing of it in target\sign-windows.log for this build') }
    }

    # Printer driver package (#31): Windows installs it only with a valid
    # catalog signature; unsigned, the printer silently stays on Letter/A4.
    $cat = Get-ChildItem -LiteralPath $tmp -Recurse -File -Filter 'docurapdf.cat' | Select-Object -First 1
    if (-not $cat) {
        $failures.Add('printer driver package: docurapdf.cat missing in the setup')
    } else {
        Test-OwnSignature 'printer driver catalog (docurapdf.cat)' $cat.FullName
        foreach ($f in 'docurapdf.inf', 'DocuraPDF-manifest.ini', 'DocuraPDF.gpd', 'DocuraPDF-pipelineconfig.xml') {
            if (-not (Test-Path -LiteralPath (Join-Path $cat.DirectoryName $f))) { $failures.Add("printer driver package: $f missing") }
        }
        # The setup script trusts only the signers it lists.
        $setupScript = Get-ChildItem -LiteralPath $tmp -Recurse -File -Filter 'printer-setup.ps1' | Select-Object -First 1
        $signer = (Get-AuthenticodeSignature -LiteralPath $cat.FullName).SignerCertificate
        if (-not $setupScript) {
            $failures.Add('printer-setup.ps1 missing in the setup')
        } elseif ($signer -and (Get-Content -LiteralPath $setupScript.FullName -Raw) -notmatch [regex]::Escape($signer.Thumbprint)) {
            $failures.Add("printer-setup.ps1 does not list the catalog signer $($signer.Thumbprint) in `$TrustedSigners")
        }
    }

    if ($Thumbprint) {
        # Own files: the app, the uninstaller and the printer driver catalog.
        $own = @('desktop-tauri.exe', 'uninstall.exe', 'printer-driver\docurapdf.cat')
        $other = Get-ChildItem -LiteralPath $tmp -Recurse -File -Include '*.exe', '*.dll' |
            Where-Object { $own -notcontains $_.FullName.Substring($tmp.Length + 1) }
        foreach ($f in $other) {
            $s = Get-AuthenticodeSignature -LiteralPath $f.FullName
            if ($s.SignerCertificate -and $s.SignerCertificate.Thumbprint -eq $Thumbprint) {
                $failures.Add("third-party file signed with the release certificate: $($f.FullName.Substring($tmp.Length + 1))")
            }
        }
        Write-Host "ok: $(@($other).Count) third-party exe/dll files not signed with the release certificate"
    }
} finally {
    Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue
}

if ($failures.Count -gt 0) {
    $failures | ForEach-Object { Write-Host "FAIL: $_" }
    Write-Host "$Setup is not a signed release build. Set DOCURA_SIGN_THUMBPRINT, log in to the signing service (SimplySign Desktop) and build again (see README, Publishing a release)."
    exit 1
}
Write-Host "signed release build: $Setup"
