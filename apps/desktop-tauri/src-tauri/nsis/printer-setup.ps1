<#
  Docura PDF - virtual printer setup.

  Run by the NSIS installer (elevated, see hooks.nsi) and by the app
  (Settings > Virtual printer, src/vprinter.rs) to register, repair or remove
  the "Docura PDF" printer. Printer name, driver, spool directory and port
  path must stay in sync with vprinter.rs, otherwise the app reports the
  printer as missing and never sees the print jobs (a test there checks it).

  The printer uses the "Microsoft PS Class Driver" (part of Windows) on a
  local port that writes each job as PostScript to docura-spool.ps. The app
  converts the job to PDF itself; Ghostscript is only an optional second
  converter.

  -Action Install is idempotent and never removes a printer. A printer that
  exists on another driver or port is moved to the driver and port above.
  That covers the test builds 1.4.90, which put the printer on "Microsoft
  Print To PDF" with the port docura-spool.pdf: it is moved back, the .pdf
  port is removed, and the log says so.

  Can also be run by hand from an elevated PowerShell to repair the printer:
    powershell -ExecutionPolicy Bypass -File printer-setup.ps1 -Action Install

  Every step is appended to %ProgramData%\DocuraPDF\printer-setup.log and
  echoed to stdout (the installer shows it in its details list).

  Exit code: 0 success, 1 failure.

  For tests (a queue under another name next to the installed printer):
  -PrinterName, -BaseDir.

  Keep this file ASCII-only: Windows PowerShell 5.1 reads BOM-less scripts in
  the ANSI code page.
#>
param(
    [ValidateSet('Install', 'Uninstall')]
    [string] $Action = 'Install',
    [string] $PrinterName = 'Docura PDF',
    [string] $BaseDir = (Join-Path $env:ProgramData 'DocuraPDF')
)

$ErrorActionPreference = 'Stop'

$DriverName  = 'Microsoft PS Class Driver'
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

function Install-DocuraPrinter {
    New-Item -ItemType Directory -Force -Path $SpoolDir | Out-Null
    # The spooler writes the job file, the user's app moves and deletes it:
    # Authenticated Users modify, SYSTEM full control.
    Invoke-Native 'icacls.exe' @($SpoolDir, '/grant', '*S-1-5-11:(OI)(CI)M', '/grant', '*S-1-5-18:(OI)(CI)F', '/T')
    Write-Log "Spool directory ready: $SpoolDir"

    Add-InboxDriver $DriverName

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
        if ($printer.DriverName -eq $OldPdfDriver) {
            Write-Log "Migration: printer '$PrinterName' is on '$OldPdfDriver' (test build 1.4.90); moving it back to '$DriverName' and '$PortPath'"
        }
        if ($printer.DriverName -ne $DriverName) {
            # Driver and port change together: each driver writes its own
            # format, and the app reads PostScript from the .ps port.
            Set-Printer -Name $PrinterName -DriverName $DriverName
            Write-Log "Printer '$PrinterName' used driver '$($printer.DriverName)'; switched to '$DriverName'"
        }
        if ($printer.PortName -ne $PortPath) {
            Set-Printer -Name $PrinterName -PortName $PortPath
            Write-Log "Printer '$PrinterName' was on port '$($printer.PortName)'; moved to '$PortPath'"
        }
    } else {
        Write-Log "Printer '$PrinterName' already installed ($DriverName)"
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
    if ($printer.DriverName -ne $DriverName -or $printer.PortName -ne $PortPath) {
        throw "printer '$PrinterName' is on '$($printer.DriverName)' / '$($printer.PortName)' after setup, expected '$DriverName' / '$PortPath'"
    }
}

function Uninstall-DocuraPrinter {
    if (Get-Printer -Name $PrinterName -ErrorAction SilentlyContinue) {
        Remove-Printer -Name $PrinterName
        Write-Log "Removed printer '$PrinterName'"
    }
    Remove-PortWithRetry $PortPath
    Remove-PortWithRetry $OldPdfPort
    Remove-Item -LiteralPath $OldRouteFile -Force -ErrorAction SilentlyContinue
}

try {
    New-Item -ItemType Directory -Force -Path $BaseDir | Out-Null
    Write-Log "Start (printer '$PrinterName', PowerShell $($PSVersionTable.PSVersion), 64-bit process: $([Environment]::Is64BitProcess))"
    if ($Action -eq 'Install') { Install-DocuraPrinter } else { Uninstall-DocuraPrinter }
    Write-Log 'Done'
    exit 0
} catch {
    Write-Log "ERROR: $($_.Exception.Message)"
    exit 1
}
