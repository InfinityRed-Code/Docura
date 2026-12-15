<#
  Docura PDF - virtual printer setup.

  Run by the NSIS installer (elevated, see hooks.nsi) and by the app
  (Settings > Virtual printer, src/vprinter.rs) to register, repair or remove
  the "Docura PDF" printer. Printer name, driver, spool directory and port
  path must stay in sync with vprinter.rs, otherwise the app reports the
  printer as missing and never sees the print jobs (a test there checks it).

  The printer writes each job to the local port docura-spool.ps: as XPS
  with our driver package, as PostScript with the class driver (the name
  of the port stays, the app tells the two apart by their content). The app
  converts the job to PDF itself; Ghostscript is only an optional second
  converter for PostScript.

  Driver (issues #31, #50): with -DriverPackage <dir> the script installs
  our own v4 driver package "Docura PDF Driver" from that directory
  (docurapdf.inf, signed catalog docurapdf.cat, DocuraPDF.gpd, manifest,
  empty filter pipeline; built by scripts/build-printer-driver.ps1). It has
  no code of its own and offers every ISO, ANSI and architectural size up
  to A0 and free sizes; the spooler writes the job as XPS. Up to 1.8 the
  package carried a PPD for Microsoft's PostScript filter under the same
  name: it is updated in place, and the paper forms the old package left
  that duplicate Windows' own sizes are removed. The import never shows a
  dialog (non-interactive), so a
  silent setup cannot hang. If the package cannot be installed (not signed,
  signer not trusted, other architecture, Windows Protected Print Mode ...)
  the printer gets the "Microsoft PS Class Driver" of Windows as before
  (Letter and A4 only) and the log says why. A printer on the class driver
  is moved to our driver (update from 1.6 and older).
  -Trust TrustedPublisher (default with -DriverPackage): Windows installs a
  driver package without a prompt only when its signer is in the machine's
  "Trusted Publishers" store. The script adds the signer of the catalog
  there, but only if the catalog signature is valid and the signer is one
  of $TrustedSigners, and notes it in trusted-publisher.txt so that
  uninstalling removes it again. -Trust None leaves the store alone.
  Without -DriverPackage: class driver only, as up to 1.6.

  -Action Install is idempotent and never removes a printer. A printer that
  exists on another driver or port is moved to our driver and port.
  That covers the test builds 1.4.90, which put the printer on "Microsoft
  Print To PDF" with the port docura-spool.pdf: it is moved back, the .pdf
  port is removed, and the log says so.

  Can also be run by hand from an elevated PowerShell to repair the printer:
    powershell -ExecutionPolicy Bypass -File printer-setup.ps1 -Action Install

  Every step is appended to %ProgramData%\DocuraPDF\printer-setup.log and
  echoed to stdout (the installer shows it in its details list).

  Exit code: 0 success, 1 failure.

  For tests (a queue under another name next to the installed printer):
  -PrinterName, -BaseDir. Uninstall removes the driver package only when no
  printer uses "Docura PDF Driver" any more, and the certificate only if
  this BaseDir's trusted-publisher.txt says the script added it.

  Keep this file ASCII-only: Windows PowerShell 5.1 reads BOM-less scripts in
  the ANSI code page.
#>
param(
    [ValidateSet('Install', 'Uninstall')]
    [string] $Action = 'Install',
    [string] $PrinterName = 'Docura PDF',
    [string] $BaseDir = (Join-Path $env:ProgramData 'DocuraPDF'),
    [string] $DriverPackage = '',
    [ValidateSet('TrustedPublisher', 'None')]
    [string] $Trust = 'TrustedPublisher'
)

$ErrorActionPreference = 'Stop'

$DriverName  = 'Microsoft PS Class Driver'
# Our v4 driver package (issue #31), see the header.
$OwnDriver   = 'Docura PDF Driver'
$OwnInf      = 'docurapdf.inf'
$OwnFiles    = @('docurapdf.inf', 'docurapdf.cat', 'DocuraPDF-manifest.ini', 'DocuraPDF.gpd', 'DocuraPDF-pipelineconfig.xml')
# SHA-1 thumbprints of the certificates allowed to sign the catalog (public
# values). scripts/build-printer-driver.ps1 refuses to sign with any other.
# Add the new one here when the certificate is renewed.
$TrustedSigners = @('EF4EDEFE87C77553B6068A663BD43C3097984F84')
$TrustRecord = Join-Path $BaseDir 'trusted-publisher.txt'
$SpoolDir    = Join-Path $BaseDir 'spool'
$PortPath    = Join-Path $SpoolDir 'docura-spool.ps'
$LogFile     = Join-Path $BaseDir 'printer-setup.log'

# Left behind by the test builds 1.4.90 (printer on "Microsoft Print To PDF").
$OldPdfDriver = 'Microsoft Print To PDF'
$OldPdfPort   = Join-Path $SpoolDir 'docura-spool.pdf'
$OldRouteFile = Join-Path $BaseDir 'route.txt'

# Written by installers before the rename to Docura PDF (never worked, but
# remove it should an elevated run have created it).
$LegacyPrinter = 'rustpdf'
$LegacyPort    = Join-Path $env:ProgramData 'rustpdf\spool\rustpdf-spool.ps'

function Write-Log([string] $Message) {
    $line = '{0:yyyy-MM-dd HH:mm:ss} [{1}] {2}' -f (Get-Date), $Action, $Message
    Write-Host $line
    try { Add-Content -LiteralPath $LogFile -Value $line -Encoding UTF8 } catch { }
}

function Invoke-Native([string] $Exe, [string[]] $Arguments) {
    # Windows PowerShell 5.1 turns stderr of a redirected native command into
    # a terminating error under 'Stop'; judge by the exit code instead.
    $ErrorActionPreference = 'Continue'
    $out = & $Exe @Arguments 2>&1 | Out-String
    if ($LASTEXITCODE -ne 0) { throw "$Exe failed (exit $LASTEXITCODE): $($out.Trim())" }
}

function Remove-PortWithRetry([string] $Name) {
    if (-not (Get-PrinterPort -Name $Name -ErrorAction SilentlyContinue)) { return }
    # The spooler releases a port a moment after its printer is deleted or
    # moved away from it.
    for ($i = 1; $i -le 5; $i++) {
        try {
            Remove-PrinterPort -Name $Name
            Write-Log "Removed port '$Name'"
            return
        } catch {
            if ($i -eq 5) { throw }
            Start-Sleep -Seconds 1
        }
    }
}

# Register the in-box driver with the spooler: directly, or from its package
# in the driver store. Throws when Windows does not have it.
function Add-InboxDriver([string] $Name) {
    if (Get-PrinterDriver -Name $Name -ErrorAction SilentlyContinue) { return }
    Write-Log "Registering driver '$Name'"
    try {
        Add-PrinterDriver -Name $Name
    } catch {
        Write-Log "Add-PrinterDriver failed ($($_.Exception.Message)); trying the driver store"
        $inf = Get-ChildItem (Join-Path $env:SystemRoot 'System32\DriverStore\FileRepository') -Filter 'prnms*.inf_*' -Directory |
            ForEach-Object { Get-ChildItem $_.FullName -Filter '*.inf' -ErrorAction SilentlyContinue } |
            Where-Object { (Get-Content $_.FullName -Raw -ErrorAction SilentlyContinue) -match [regex]::Escape($Name) } |
            Select-Object -First 1 -ExpandProperty FullName
        if (-not $inf) { throw "'$Name' not found in the Windows driver store" }
        # pnputil also exits non-zero for "already in the store" / "reboot
        # required"; Add-PrinterDriver below is the real check.
        try { Invoke-Native 'pnputil.exe' @('/add-driver', $inf, '/install') }
        catch { Write-Log $_.Exception.Message }
        Add-PrinterDriver -Name $Name
    }
}

# Put a driver package into the driver store without any dialog: an
# unsigned package or an untrusted signer fails instead of asking (pnputil
# would ask, and a silent setup would hang on the hidden question).
function Import-DriverPackageQuietly([string] $Inf) {
    if (-not ('DocuraSetup.Native' -as [type])) {
        Add-Type -Namespace DocuraSetup -Name Native -MemberDefinition @'
[DllImport("setupapi.dll", SetLastError = true)]
public static extern bool SetupSetNonInteractiveMode(bool nonInteractive);
[DllImport("setupapi.dll", CharSet = CharSet.Unicode, SetLastError = true)]
public static extern bool SetupCopyOEMInfW(string source, string mediaRoot, int mediaType, int style,
    System.Text.StringBuilder dest, int destSize, IntPtr required, IntPtr component);
'@
    }
    [void][DocuraSetup.Native]::SetupSetNonInteractiveMode($true)
    try {
        $dest = New-Object System.Text.StringBuilder 520
        # SPOST_PATH = 1
        $ok = [DocuraSetup.Native]::SetupCopyOEMInfW($Inf, $null, 1, 0, $dest, 520, [IntPtr]::Zero, [IntPtr]::Zero)
        $err = [Runtime.InteropServices.Marshal]::GetLastWin32Error()
    } finally {
        [void][DocuraSetup.Native]::SetupSetNonInteractiveMode($false)
    }
    if ($ok) { return $dest.ToString() }
    $text = (New-Object ComponentModel.Win32Exception $err).Message
    $hint = switch ('0x{0:X8}' -f $err) {
        '0xE0000242' { ' The signer is not in the Trusted Publishers store of this computer.' }
        '0xE0000243' { ' The signer is marked as not trusted on this computer.' }
        '0xE000022F' { ' The package has no valid catalog signature.' }
        '0x800B0100' { ' The catalog is not signed.' }
        default { '' }
    }
    throw ("the driver store refused the package (error 0x{0:X8}: {1}){2}" -f $err, $text, $hint)
}

# oemNN.inf of our package(s) in the driver store.
function Get-OwnOemInfs {
    $out = & pnputil.exe /enum-drivers 2>&1 | Out-String
    $out = $out -replace '\s+', ' '
    $res = @()
    foreach ($m in [regex]::Matches($out, '(oem\d+\.inf)\s+[^:]{1,30}:\s+' + [regex]::Escape($OwnInf), 'IgnoreCase')) { $res += $m.Groups[1].Value }
    return $res
}

function Test-SignerTrusted([string] $Thumbprint) {
    return [bool](Get-ChildItem Cert:\LocalMachine\TrustedPublisher | Where-Object Thumbprint -eq $Thumbprint)
}

# Install "Docura PDF Driver" from $DriverPackage. Returns $null on success,
# otherwise why it is not possible (the caller falls back to the class
# driver).
function Install-OwnDriver {
    foreach ($f in $OwnFiles) {
        if (-not (Test-Path -LiteralPath (Join-Path $DriverPackage $f))) { return "the driver package in '$DriverPackage' is incomplete ($f is missing)" }
    }
    if (-not [Environment]::Is64BitOperatingSystem -or $env:PROCESSOR_ARCHITECTURE -ne 'AMD64') {
        return "the driver package is for x64 Windows only (this is $env:PROCESSOR_ARCHITECTURE)"
    }
    $cat = Join-Path $DriverPackage 'docurapdf.cat'
    $sig = Get-AuthenticodeSignature -LiteralPath $cat
    if ($sig.Status -eq 'NotSigned') { return 'the driver package is not signed (development build)' }
    if ($sig.Status -ne 'Valid') { return "the signature of the driver package is not valid ($($sig.Status): $($sig.StatusMessage))" }
    $signer = $sig.SignerCertificate
    if ($TrustedSigners -notcontains $signer.Thumbprint) { return "the driver package is signed by an unknown certificate ($($signer.Subject), $($signer.Thumbprint))" }
    Write-Log "Driver package signed by '$($signer.Subject)' ($($signer.Thumbprint)), timestamp: $([bool]$sig.TimeStamperCertificate)"

    if (-not (Test-SignerTrusted $signer.Thumbprint) -and $Trust -eq 'None') {
        Write-Log "The signer is not in the machine's Trusted Publishers store and -Trust None leaves it out; trying the import anyway"
    } elseif (-not (Test-SignerTrusted $signer.Thumbprint)) {
        try {
            $store = New-Object Security.Cryptography.X509Certificates.X509Store 'TrustedPublisher', 'LocalMachine'
            $store.Open('ReadWrite')
            try { $store.Add($signer) } finally { $store.Close() }
        } catch {
            return "the signer could not be added to the Trusted Publishers store ($($_.Exception.Message -replace '\s+', ' '))"
        }
        Set-Content -LiteralPath $TrustRecord -Value $signer.Thumbprint -Encoding ASCII
        Write-Log "Added '$($signer.Subject)' ($($signer.Thumbprint)) to LocalMachine\TrustedPublisher (removed again on uninstall)"
    }

    try {
        $oem = Import-DriverPackageQuietly (Join-Path $DriverPackage $OwnInf)
        Write-Log "Driver package in the driver store as $oem"
        Add-PrinterDriver -Name $OwnDriver
    } catch {
        return ($_.Exception.Message -replace '\s+', ' ').Trim()
    }
    if (-not (Get-PrinterDriver -Name $OwnDriver -ErrorAction SilentlyContinue)) { return "'$OwnDriver' is not registered after Add-PrinterDriver" }
    Write-Log "Driver '$OwnDriver' registered"
    # After an update the driver uses the new package; older versions of it
    # stay in the driver store until removed.
    $current = Split-Path -Leaf $oem
    foreach ($old in Get-OwnOemInfs | Where-Object { $_ -ne $current }) {
        try { Invoke-Native 'pnputil.exe' @('/delete-driver', $old); Write-Log "Removed older driver package $old from the driver store" }
        catch { Write-Log "Older driver package $old stays in the driver store until uninstall (still in use)" }
    }
    Remove-OldPaperForms
    return $null
}

# Paper forms the PPD package of 1.8 put into the form database for sizes
# Windows has itself: with the GPD package they would show twice in the
# paper list ("A4" and "A4 210 x 297 mm"). Its forms for the other sizes
# (A0, ISO B, Arch ...) carry the names the GPD uses and stay.
$OldPpdForms = @('A2 420 x 594 mm', 'A3 297 x 420 mm', 'A4 210 x 297 mm', 'A5 148 x 210 mm', 'A6 105 x 148 mm',
    'B4 (JIS) 257 x 364 mm', 'B5 (JIS) 182 x 257 mm', 'Letter 8.5 x 11 in', 'Legal 8.5 x 14 in', 'Executive 7.25 x 10.5 in',
    'Statement 5.5 x 8.5 in', 'Tabloid (ANSI B) 11 x 17 in', 'Ledger 17 x 11 in', 'ANSI C 17 x 22 in', 'ANSI D 22 x 34 in',
    'ANSI E 34 x 44 in')

function Remove-OldPaperForms {
    try {
        if (-not ('DocuraSetup.Forms' -as [type])) {
            Add-Type -Namespace DocuraSetup -Name Forms -MemberDefinition @'
[DllImport("winspool.drv", CharSet = CharSet.Unicode, SetLastError = true)]
public static extern bool OpenPrinterW(string name, out IntPtr h, IntPtr defaults);
[DllImport("winspool.drv", CharSet = CharSet.Unicode, SetLastError = true)]
public static extern bool DeleteFormW(IntPtr h, string name);
[DllImport("winspool.drv", SetLastError = true)]
public static extern bool ClosePrinter(IntPtr h);
'@
        }
        $h = [IntPtr]::Zero
        if (-not [DocuraSetup.Forms]::OpenPrinterW([NullString]::Value, [ref]$h, [IntPtr]::Zero)) { return }
        try {
            $gone = @($OldPpdForms | Where-Object { [DocuraSetup.Forms]::DeleteFormW($h, $_) })
        } finally { [void][DocuraSetup.Forms]::ClosePrinter($h) }
        if ($gone.Count) { Write-Log "Removed $($gone.Count) paper forms of the old PPD package that duplicate Windows' own sizes" }
    } catch {
        Write-Log "Paper forms of the old PPD package stay: $($_.Exception.Message)"
    }
}

# Remove "Docura PDF Driver", its package and the certificate this script
# trusted, once no printer uses the driver any more.
function Uninstall-OwnDriver {
    if (Get-Printer | Where-Object DriverName -eq $OwnDriver) { Write-Log "Driver '$OwnDriver' stays: another printer uses it"; return }
    if (Get-PrinterDriver -Name $OwnDriver -ErrorAction SilentlyContinue) {
        Remove-PrinterDriver -Name $OwnDriver
        Write-Log "Removed driver '$OwnDriver'"
    }
    foreach ($oem in Get-OwnOemInfs) {
        try { Invoke-Native 'pnputil.exe' @('/delete-driver', $oem); Write-Log "Removed driver package $oem from the driver store" }
        catch { Write-Log "Driver package $oem stays: $($_.Exception.Message)" }
    }
    if (Test-Path -LiteralPath $TrustRecord) {
        $thumb = (Get-Content -LiteralPath $TrustRecord -TotalCount 1).Trim()
        Get-ChildItem Cert:\LocalMachine\TrustedPublisher | Where-Object Thumbprint -eq $thumb | ForEach-Object {
            Remove-Item -LiteralPath $_.PSPath
            Write-Log "Removed certificate $thumb from LocalMachine\TrustedPublisher"
        }
        Remove-Item -LiteralPath $TrustRecord -Force
    }
}

function Install-DocuraPrinter {
    New-Item -ItemType Directory -Force -Path $SpoolDir | Out-Null
    # The spooler writes the job file, the user's app moves and deletes it:
    # Authenticated Users modify, SYSTEM full control.
    Invoke-Native 'icacls.exe' @($SpoolDir, '/grant', '*S-1-5-11:(OI)(CI)M', '/grant', '*S-1-5-18:(OI)(CI)F', '/T')
    Write-Log "Spool directory ready: $SpoolDir"

    # The class driver is always registered: it is the fallback.
    Add-InboxDriver $DriverName

    $Target = $DriverName
    if ($DriverPackage) {
        $why = Install-OwnDriver
        if ($null -eq $why) {
            $Target = $OwnDriver
        } elseif (Get-PrinterDriver -Name $OwnDriver -ErrorAction SilentlyContinue) {
            Write-Log "Driver package not installed again: $why. '$OwnDriver' from an earlier setup stays in use"
            $Target = $OwnDriver
        } else {
            Write-Log "NOTE: '$OwnDriver' could not be installed: $why. The printer uses '$DriverName' instead, which offers only Letter and A4 (no larger or free paper sizes)."
        }
    }

    $legacy = Get-Printer -Name $LegacyPrinter -ErrorAction SilentlyContinue
    if ($legacy -and $legacy.PortName -eq $LegacyPort) {
        Remove-Printer -Name $LegacyPrinter
        Write-Log "Removed legacy printer '$LegacyPrinter'"
        Remove-PortWithRetry $LegacyPort
    }

    if (-not (Get-PrinterPort -Name $PortPath -ErrorAction SilentlyContinue)) {
        Add-PrinterPort -Name $PortPath
        Write-Log "Added port '$PortPath'"
    }

    $printer = Get-Printer -Name $PrinterName -ErrorAction SilentlyContinue
    if (-not $printer) {
        Add-Printer -Name $PrinterName -DriverName $Target -PortName $PortPath
        Write-Log "Added printer '$PrinterName' ($Target)"
    } elseif ($printer.PortName -ne $PortPath -or $printer.DriverName -ne $Target) {
        if ($printer.DriverName -eq $OldPdfDriver) {
            Write-Log "Migration: printer '$PrinterName' is on '$OldPdfDriver' (test build 1.4.90); moving it back to '$Target' and '$PortPath'"
        } elseif ($printer.DriverName -eq $DriverName -and $Target -eq $OwnDriver) {
            Write-Log "Migration: printer '$PrinterName' is on '$DriverName' (Letter/A4 only); moving it to '$OwnDriver' (all sizes up to A0, free sizes)"
        }
        if ($printer.DriverName -ne $Target) {
            # Driver and port change together: each driver writes its own
            # format, and the app reads PostScript from the .ps port.
            Set-Printer -Name $PrinterName -DriverName $Target
            Write-Log "Printer '$PrinterName' used driver '$($printer.DriverName)'; switched to '$Target'"
        }
        if ($printer.PortName -ne $PortPath) {
            Set-Printer -Name $PrinterName -PortName $PortPath
            Write-Log "Printer '$PrinterName' was on port '$($printer.PortName)'; moved to '$PortPath'"
        }
    } else {
        Write-Log "Printer '$PrinterName' already installed ($Target)"
    }

    # What the test builds 1.4.90 left behind. A job that was printed but not
    # collected is kept: the port goes, the file stays.
    try { Remove-PortWithRetry $OldPdfPort }
    catch { Write-Log "Port '$OldPdfPort' stays: $($_.Exception.Message)" }
    if (Test-Path -LiteralPath $OldRouteFile) {
        Remove-Item -LiteralPath $OldRouteFile -Force -ErrorAction SilentlyContinue
        Write-Log "Removed '$OldRouteFile' (printer route setting of the test builds)"
    }

    $printer = Get-Printer -Name $PrinterName -ErrorAction SilentlyContinue
    if (-not $printer) { throw "printer '$PrinterName' is missing after setup" }
    if ($printer.DriverName -ne $Target -or $printer.PortName -ne $PortPath) {
        throw "printer '$PrinterName' is on '$($printer.DriverName)' / '$($printer.PortName)' after setup, expected '$Target' / '$PortPath'"
    }
    Write-Log "Result: printer '$PrinterName' uses '$Target'"
}

function Uninstall-DocuraPrinter {
    if (Get-Printer -Name $PrinterName -ErrorAction SilentlyContinue) {
        Remove-Printer -Name $PrinterName
        Write-Log "Removed printer '$PrinterName'"
    }
    Remove-PortWithRetry $PortPath
    Remove-PortWithRetry $OldPdfPort
    Remove-Item -LiteralPath $OldRouteFile -Force -ErrorAction SilentlyContinue
    Uninstall-OwnDriver
}

try {
    New-Item -ItemType Directory -Force -Path $BaseDir | Out-Null
    Write-Log "Start (printer '$PrinterName', PowerShell $($PSVersionTable.PSVersion), 64-bit process: $([Environment]::Is64BitProcess), driver package: $(if ($DriverPackage) { "'$DriverPackage', trust $Trust" } else { 'none' }))"
    if ($Action -eq 'Install') { Install-DocuraPrinter } else { Uninstall-DocuraPrinter }
    Write-Log 'Done'
    exit 0
} catch {
    Write-Log "ERROR: $($_.Exception.Message)"
    exit 1
}
