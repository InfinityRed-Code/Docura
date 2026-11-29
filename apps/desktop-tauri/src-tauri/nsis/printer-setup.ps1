<#
  Docura PDF - virtual printer setup.

  Run by the NSIS installer (elevated, see hooks.nsi) and by the app
  (Settings > Virtual printer, src/vprinter.rs) to register, switch or remove
  the "Docura PDF" printer. Printer name, drivers, spool directory and port
  paths must stay in sync with vprinter.rs, otherwise the app reports the
  printer as missing and never sees the print jobs (a test there checks it).

  -Mode selects how print jobs reach the app:
    Pdf         "Microsoft Print To PDF" (part of Windows) writes the finished
                PDF to docura-spool.pdf. The standard route; needs nothing
                else. If the Windows feature "Microsoft Print to PDF" is
                turned off, it is turned on (DISM).
    PostScript  The fallback: "Microsoft PS Class Driver" writes PostScript to
                docura-spool.ps and the app converts it with Ghostscript,
                which the user has to install.
    Auto        (default, used by the installer) PostScript if that was chosen
                on this computer before (-Mode PostScript, remembered in
                route.txt), otherwise Pdf. A printer of an older version
                (PostScript without that note) is switched to Pdf. If the PDF
                driver cannot be made available, the PostScript printer is
                kept or installed instead, so that there is a printer at all,
                and the exit code says so.
  An existing printer is switched to the driver and port of the mode; it is
  never removed by -Action Install.

  Can also be run by hand from an elevated PowerShell to repair the printer:
    powershell -ExecutionPolicy Bypass -File printer-setup.ps1 -Action Install

  Every step is appended to %ProgramData%\DocuraPDF\printer-setup.log and
  echoed to stdout (the installer shows it in its details list).

  Exit code:
    0  success
    1  failure
    2  Auto only: the Windows feature "Microsoft Print to PDF" could not be
       turned on; the PostScript printer (fallback) is in place
    3  Auto only: the feature was turned on but needs a restart of Windows;
       the PostScript printer (fallback) is in place until the setup runs
       again after the restart

  For tests (a queue under another name next to the installed printer, and
  the cases a test machine does not have): -PrinterName, -BaseDir, -PdfDriver,
  -FeatureResult (pretend DISM answered with this instead of running it).

  Keep this file ASCII-only: Windows PowerShell 5.1 reads BOM-less scripts in
  the ANSI code page.
#>
param(
    [ValidateSet('Install', 'Uninstall')]
    [string] $Action = 'Install',
    [ValidateSet('Auto', 'Pdf', 'PostScript')]
    [string] $Mode = 'Auto',
    [string] $PrinterName = 'Docura PDF',
    [string] $BaseDir = (Join-Path $env:ProgramData 'DocuraPDF'),
    [string] $PdfDriver = 'Microsoft Print To PDF',
    [ValidateSet('', 'Enabled', 'Restart', 'Failed')]
    [string] $FeatureResult = ''
)

$ErrorActionPreference = 'Stop'

$PsDriver    = 'Microsoft PS Class Driver'
$PdfFeature  = 'Printing-PrintToPDFServices-Features'
$SpoolDir    = Join-Path $BaseDir 'spool'
$PsPort      = Join-Path $SpoolDir 'docura-spool.ps'
$PdfPort     = Join-Path $SpoolDir 'docura-spool.pdf'
$LogFile     = Join-Path $BaseDir 'printer-setup.log'
# The route chosen explicitly on this computer ("PostScript" or "Pdf").
$RouteFile   = Join-Path $BaseDir 'route.txt'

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
    # The spooler releases a port a moment after its printer is deleted.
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

function Test-Driver([string] $Name) {
    return [bool](Get-PrinterDriver -Name $Name -ErrorAction SilentlyContinue)
}

# Register an in-box driver with the spooler: directly, or from its package
# in the driver store. Throws when Windows does not have it.
function Add-InboxDriver([string] $Name) {
    if (Test-Driver $Name) { return }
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

# Turn on the Windows feature that carries "Microsoft Print To PDF".
# Returns 'Enabled', 'Restart' (turned on, Windows has to restart first) or
# 'Failed'. Never asks anything and never restarts.
function Enable-PdfFeature {
    if ($FeatureResult) {
        Write-Log "Windows feature '$PdfFeature': pretending '$FeatureResult' (test)"
        return $FeatureResult
    }
    Write-Log "Turning on the Windows feature '$PdfFeature' (DISM)"
    $dism = Join-Path $env:SystemRoot 'System32\dism.exe'
    $ErrorActionPreference = 'Continue'
    $out = & $dism /Online /Enable-Feature "/FeatureName:$PdfFeature" /All /NoRestart /Quiet 2>&1 | Out-String
    $code = $LASTEXITCODE
    if ($out.Trim()) { Write-Log "DISM: $($out.Trim() -replace '\s+', ' ')" }
    if ($code -eq 0) { Write-Log 'DISM: feature turned on'; return 'Enabled' }
    if ($code -eq 3010) { Write-Log 'DISM: feature turned on, restart required (exit 3010)'; return 'Restart' }
    Write-Log "DISM failed (exit $code)"
    return 'Failed'
}

# Make the driver of the PDF route available. Returns 'Ok', 'Restart' or
# 'Failed'.
function Initialize-PdfDriver {
    try { Add-InboxDriver $PdfDriver } catch { Write-Log "'$PdfDriver' is not available: $($_.Exception.Message)" }
    if (Test-Driver $PdfDriver) { return 'Ok' }
    $feature = Enable-PdfFeature
    if ($feature -eq 'Enabled') {
        try { Add-InboxDriver $PdfDriver } catch { Write-Log "'$PdfDriver' is still not available: $($_.Exception.Message)" }
        if (Test-Driver $PdfDriver) { return 'Ok' }
        return 'Failed'
    }
    return $feature
}

function Read-ChosenRoute {
    try {
        $text = (Get-Content -LiteralPath $RouteFile -ErrorAction Stop | Select-Object -First 1).Trim()
        if ($text -eq 'PostScript' -or $text -eq 'Pdf') { return $text }
    } catch { }
    return ''
}

# Returns the exit code.
function Install-DocuraPrinter {
    New-Item -ItemType Directory -Force -Path $SpoolDir | Out-Null
    # The spooler writes the job file, the user's app moves and deletes it:
    # Authenticated Users modify, SYSTEM full control.
    Invoke-Native 'icacls.exe' @($SpoolDir, '/grant', '*S-1-5-11:(OI)(CI)M', '/grant', '*S-1-5-18:(OI)(CI)F', '/T')
    Write-Log "Spool directory ready: $SpoolDir"

    $route = $Mode
    if ($Mode -eq 'Auto') {
        $route = 'Pdf'
        if ((Read-ChosenRoute) -eq 'PostScript') { $route = 'PostScript' }
        Write-Log "Mode Auto: route $route"
    }
    $exit = 0
    if ($route -eq 'Pdf') {
        $driver = Initialize-PdfDriver
        if ($driver -ne 'Ok') {
            $why = "the Windows feature 'Microsoft Print to PDF' ($PdfFeature) could not be turned on"
            if ($driver -eq 'Restart') { $why = "the Windows feature 'Microsoft Print to PDF' ($PdfFeature) was turned on, but Windows has to restart before it can be used" }
            if ($Mode -ne 'Auto') { throw "'$PdfDriver' is not available: $why" }
            Write-Log "'$PdfDriver' is not available: $why. Using the PostScript printer (fallback, needs Ghostscript) instead."
            $route = 'PostScript'
            $exit = 2
            if ($driver -eq 'Restart') { $exit = 3 }
        }
    }
    if ($route -eq 'Pdf') {
        $DriverName = $PdfDriver; $PortPath = $PdfPort; $OtherPort = $PsPort
    } else {
        $DriverName = $PsDriver; $PortPath = $PsPort; $OtherPort = $PdfPort
        Add-InboxDriver $PsDriver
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
        Add-Printer -Name $PrinterName -DriverName $DriverName -PortName $PortPath
        Write-Log "Added printer '$PrinterName' ($DriverName)"
    } elseif ($printer.PortName -ne $PortPath -or $printer.DriverName -ne $DriverName) {
        if ($printer.DriverName -ne $DriverName) {
            # The other route: the driver has to change together with the
            # port, each driver writes its own format.
            Set-Printer -Name $PrinterName -DriverName $DriverName
            Write-Log "Printer '$PrinterName' used driver '$($printer.DriverName)'; switched to '$DriverName'"
        }
        if ($printer.PortName -ne $PortPath) {
            Set-Printer -Name $PrinterName -PortName $PortPath
            Write-Log "Printer '$PrinterName' existed on port '$($printer.PortName)'; moved to '$PortPath'"
        }
    } else {
        Write-Log "Printer '$PrinterName' already installed ($DriverName)"
    }
    # The port of the other route is of no use any more.
    try { Remove-PortWithRetry $OtherPort }
    catch { Write-Log "Port '$OtherPort' stays: $($_.Exception.Message)" }

    $printer = Get-Printer -Name $PrinterName -ErrorAction SilentlyContinue
    if (-not $printer) { throw "printer '$PrinterName' is missing after setup" }
    if ($printer.DriverName -ne $DriverName -or $printer.PortName -ne $PortPath) {
        throw "printer '$PrinterName' is on '$($printer.DriverName)' / '$($printer.PortName)' after setup, expected '$DriverName' / '$PortPath'"
    }
    if ($Mode -ne 'Auto') {
        # Remembered for later runs with -Mode Auto (updates).
        Set-Content -LiteralPath $RouteFile -Value $Mode -Encoding ASCII
    }
    return $exit
}

function Uninstall-DocuraPrinter {
    if (Get-Printer -Name $PrinterName -ErrorAction SilentlyContinue) {
        Remove-Printer -Name $PrinterName
        Write-Log "Removed printer '$PrinterName'"
    }
    Remove-PortWithRetry $PsPort
    Remove-PortWithRetry $PdfPort
    Remove-Item -LiteralPath $RouteFile -Force -ErrorAction SilentlyContinue
}

try {
    New-Item -ItemType Directory -Force -Path $BaseDir | Out-Null
    Write-Log "Start (mode $Mode, printer '$PrinterName', PowerShell $($PSVersionTable.PSVersion), 64-bit process: $([Environment]::Is64BitProcess))"
    $code = 0
    # Whatever a cmdlet in there may print: the exit code comes last.
    if ($Action -eq 'Install') { $code = @(Install-DocuraPrinter)[-1] } else { Uninstall-DocuraPrinter }
    if ($code -eq 0) { Write-Log 'Done' } else { Write-Log "Done with the fallback printer (exit code $code)" }
    exit $code
} catch {
    Write-Log "ERROR: $($_.Exception.Message)"
    exit 1
}
