<#
  The one test of the driver package "Docura PDF Driver" (issue #31) that
  needs administrator rights. Run it elevated (one UAC prompt):

    Start-Process powershell.exe -Verb RunAs -Wait -ArgumentList '-NoProfile -ExecutionPolicy Bypass -File scripts\printer-driver-admin-test.ps1 -Out <dir> -Hashes <file=sha256;...>'

  Inputs (built beforehand without rights, see docs/printer-driver.md):
    target\printer-driver           signed package 1.0.0.0
    target\printer-driver-1001      signed package 1.0.0.1 (DriverVer bumped)
    target\printer-driver-unsigned  unsigned catalog
    apps\desktop-tauri\src-tauri\nsis\printer-setup.ps1
    apps\desktop-tauri\src-tauri\testdata\print-sizes.ps1
  They are copied into an admin-only folder under %ProgramData% first and
  used only if their SHA-256 matches -Hashes (computed by the caller), so a
  process without rights cannot swap them during the run.

  Works on a test queue "Docura Admin Test" with its own BaseDir; the
  installed printer "Docura PDF" is not touched. Cleans up everything at the
  end, also after an error: test queue, ports, "Docura PDF Driver", our
  packages in the driver store, the certificate in TrustedPublisher (only
  if it was not there before).

  Answers (written to <Out>\result.json and <Out>\admin-test.log):
   1. unsigned package, signed package with an untrusted signer:
      non-interactive import refused, with which error?
   2. signer in LocalMachine\TrustedPublisher: import silent?
   3. RequiredClass to the Microsoft PS Class Driver: driver registered,
      which files belong to it?
   4. capabilities: GDI paper list, XPS PrintCapabilities (sizes, colour,
      imageable area); jobs per size (print-sizes.ps1) under <Out>\jobs.
   5. printer-setup.ps1: class driver -> package (migration), repeat,
      update 1.0.0.0 -> 1.0.0.1, uninstall leaves nothing behind.

  Keep this file ASCII-only: Windows PowerShell 5.1 reads BOM-less scripts in
  the ANSI code page.
#>
param(
    [Parameter(Mandatory = $true)] [string] $Out,
    [Parameter(Mandatory = $true)] [string] $Hashes,
    # Install: put the package on the queue "Docura Kept Test" and leave it
    # there (tests with Word, Excel ... without rights); Uninstall: remove
    # it again. Full (default): the whole test, nothing stays.
    [ValidateSet('Full', 'Install', 'Uninstall')]
    [string] $Only = 'Full'
)

$ErrorActionPreference = 'Stop'
$Repo = Split-Path -Parent $PSScriptRoot
$Work = Join-Path $env:ProgramData 'DocuraDriverAdminTest'
$In = Join-Path $Work 'in'
$TestBase = Join-Path $Work 'base'
if ($Only -ne 'Full') { $TestBase = Join-Path $env:ProgramData 'DocuraDriverKeptTest' }
$Queue = if ($Only -eq 'Full') { 'Docura Admin Test' } else { 'Docura Kept Test' }
$OwnDriver = 'Docura PDF Driver'
$ClassDriver = 'Microsoft PS Class Driver'
$Thumb = 'EF4EDEFE87C77553B6068A663BD43C3097984F84'

New-Item -ItemType Directory -Force -Path $Out | Out-Null
$Log = Join-Path $Out 'admin-test.log'
$Result = [ordered]@{ Started = (Get-Date).ToString('s'); Steps = [ordered]@{} }

function Write-Log([string] $Message) {
    $line = '{0:HH:mm:ss} {1}' -f (Get-Date), $Message
    Write-Host $line
    Add-Content -LiteralPath $Log -Value $line -Encoding UTF8
}

function Set-Step([string] $Name, $Value) {
    $Result.Steps[$Name] = $Value
    Write-Log ("RESULT {0}: {1}" -f $Name, ($Value | ConvertTo-Json -Compress -Depth 5))
}

function Get-OwnOemInfs {
    $res = @()
    foreach ($d in Get-WindowsDriver -Online -ErrorAction SilentlyContinue | Where-Object { $_.OriginalFileName -like '*\docurapdf.inf' }) {
        $res += [ordered]@{ Oem = $d.Driver; Version = $d.Version; Date = $d.Date.ToString('yyyy-MM-dd') }
    }
    return $res
}

function Test-Trusted { [bool](Get-ChildItem Cert:\LocalMachine\TrustedPublisher | Where-Object Thumbprint -eq $Thumb) }

Add-Type -Namespace DocuraAdminTest -Name Native -MemberDefinition @'
[DllImport("setupapi.dll", SetLastError = true)]
public static extern bool SetupSetNonInteractiveMode(bool nonInteractive);
[DllImport("setupapi.dll", CharSet = CharSet.Unicode, SetLastError = true)]
public static extern bool SetupCopyOEMInfW(string source, string mediaRoot, int mediaType, int style,
    System.Text.StringBuilder dest, int destSize, IntPtr required, IntPtr component);
'@

# Same call as Import-DriverPackageQuietly in printer-setup.ps1.
function Import-Quietly([string] $Inf) {
    [void][DocuraAdminTest.Native]::SetupSetNonInteractiveMode($true)
    try {
        $dest = New-Object System.Text.StringBuilder 520
        $ok = [DocuraAdminTest.Native]::SetupCopyOEMInfW($Inf, $null, 1, 0, $dest, 520, [IntPtr]::Zero, [IntPtr]::Zero)
        $err = [Runtime.InteropServices.Marshal]::GetLastWin32Error()
    } finally { [void][DocuraAdminTest.Native]::SetupSetNonInteractiveMode($false) }
    return [ordered]@{ Ok = $ok; Oem = $(if ($ok) { Split-Path -Leaf $dest.ToString() } else { $null }); Error = ('0x{0:X8}' -f $err); Text = (New-Object ComponentModel.Win32Exception $err).Message }
}

function Invoke-Setup([string[]] $SetupArgs) {
    $setup = Join-Path $In 'printer-setup.ps1'
    $ErrorActionPreference = 'Continue'
    $text = & powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File $setup @SetupArgs -PrinterName $Queue -BaseDir $TestBase 2>&1 | Out-String
    $code = $LASTEXITCODE
    Add-Content -LiteralPath $Log -Value $text -Encoding UTF8
    $p = Get-Printer -Name $Queue -ErrorAction SilentlyContinue
    return [ordered]@{
        Exit = $code
        Driver = $(if ($p) { $p.DriverName } else { $null })
        Lines = @($text -split "`r?`n" | Where-Object { $_ -match 'Migration|NOTE|Result:|ERROR|Added .* TrustedPublisher|Removed|driver store as|not installed again|signed by' } | ForEach-Object { ($_ -replace '^\S+ \S+ \[\w+\] ', '').Trim() })
    }
}

function Remove-Everything {
    Write-Log 'Cleanup'
    try { Remove-Printer -Name $Queue -ErrorAction SilentlyContinue } catch { }
    Get-PrinterPort | Where-Object Name -like "$TestBase*" | ForEach-Object { $port = $_.Name; try { Remove-PrinterPort -Name $port } catch { Write-Log "port $port stays: $_" } }
    if (-not (Get-Printer | Where-Object DriverName -eq $OwnDriver)) {
        try { Remove-PrinterDriver -Name $OwnDriver -ErrorAction SilentlyContinue } catch { }
        foreach ($o in Get-OwnOemInfs) {
            $ErrorActionPreference = 'Continue'
            & pnputil.exe /delete-driver $o.Oem /force 2>&1 | Out-Null
            Write-Log "pnputil /delete-driver $($o.Oem): exit $LASTEXITCODE"
        }
    } else { Write-Log "another printer uses '$OwnDriver', driver stays" }
    if (-not $script:TrustedBefore) {
        Get-ChildItem Cert:\LocalMachine\TrustedPublisher | Where-Object Thumbprint -eq $Thumb | Remove-Item -ErrorAction SilentlyContinue
    }
}

try {
    $id = [Security.Principal.WindowsIdentity]::GetCurrent()
    if (-not (New-Object Security.Principal.WindowsPrincipal $id).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) { throw 'not elevated' }
    Write-Log "Start as $($id.Name), Windows $([Environment]::OSVersion.Version), $env:PROCESSOR_ARCHITECTURE"
    $script:TrustedBefore = Test-Trusted
    $Result.TrustedBefore = $script:TrustedBefore
    $Result.OemBefore = @(Get-OwnOemInfs)
    $Result.DocuraPdfPrinter = (Get-Printer -Name 'Docura PDF' -ErrorAction SilentlyContinue | Select-Object -ExpandProperty DriverName)
    if ($script:TrustedBefore) { Write-Log 'WARNING: signer already in TrustedPublisher, step 1b says nothing' }

    # Inputs into an admin-only folder, then check their hashes.
    Remove-Item -LiteralPath $Work -Recurse -Force -ErrorAction SilentlyContinue
    New-Item -ItemType Directory -Force -Path $In | Out-Null
    & icacls.exe $Work /inheritance:r /grant:r '*S-1-5-32-544:(OI)(CI)F' '*S-1-5-18:(OI)(CI)F' | Out-Null
    foreach ($d in 'printer-driver', 'printer-driver-1001', 'printer-driver-unsigned') {
        Copy-Item -LiteralPath (Join-Path $Repo "target\$d") -Destination (Join-Path $In $d) -Recurse
    }
    Copy-Item -LiteralPath (Join-Path $Repo 'apps\desktop-tauri\src-tauri\nsis\printer-setup.ps1') -Destination $In
    Copy-Item -LiteralPath (Join-Path $Repo 'apps\desktop-tauri\src-tauri\testdata\print-sizes.ps1') -Destination $In
    $want = @{}
    foreach ($pair in $Hashes -split ';') { if ($pair) { $k, $v = $pair -split '=', 2; $want[$k] = $v.ToUpper() } }
    $files = Get-ChildItem -LiteralPath $In -Recurse -File
    if ($files.Count -ne $want.Count) { throw "expected $($want.Count) input files, found $($files.Count)" }
    foreach ($f in $files) {
        $rel = $f.FullName.Substring($In.Length + 1).Replace('\', '/')
        $h = (Get-FileHash -LiteralPath $f.FullName -Algorithm SHA256).Hash
        if ($want[$rel] -ne $h) { throw "hash mismatch for $rel" }
    }
    Write-Log "Inputs copied to $In, $($files.Count) hashes match"

    if ($Only -eq 'Install') {
        $r = Invoke-Setup @('-Action', 'Install', '-DriverPackage', (Join-Path $In 'printer-driver'))
        $r.TrustedAfter = Test-Trusted
        Set-Step 'kept-install' $r
        $Result.Outcome = 'installed'
        return
    }
    if ($Only -eq 'Uninstall') {
        $r = Invoke-Setup @('-Action', 'Uninstall')
        Set-Step 'kept-uninstall' $r
        Remove-Item -LiteralPath $TestBase -Recurse -Force -ErrorAction SilentlyContinue
        $Result.Outcome = 'uninstalled'
        return
    }

    # 1a. Unsigned package, non-interactive.
    $r = Import-Quietly (Join-Path $In 'printer-driver-unsigned\docurapdf.inf')
    Set-Step '1a-unsigned-import' $r
    if ($r.Ok) { Remove-Everything }
    # 1b. Signed, signer not trusted, non-interactive.
    $r = Import-Quietly (Join-Path $In 'printer-driver\docurapdf.inf')
    Set-Step '1b-signed-untrusted-import' $r
    if ($r.Ok) { Remove-Everything }

    # 5a. Test queue on the class driver (as installed by 1.6).
    Set-Step '5a-install-class-driver' (Invoke-Setup @('-Action', 'Install'))

    # 2 + 5b. With the package: trust, silent import, migration.
    $t0 = Get-Date
    $r = Invoke-Setup @('-Action', 'Install', '-DriverPackage', (Join-Path $In 'printer-driver'))
    $r.Seconds = [int]((Get-Date) - $t0).TotalSeconds
    $r.TrustedAfter = Test-Trusted
    $r.Oem = @(Get-OwnOemInfs)
    Set-Step '2-5b-install-package-migrate' $r

    # 3. The driver as the spooler sees it.
    $drv = Get-PrinterDriver -Name $OwnDriver -ErrorAction SilentlyContinue
    if ($drv) {
        Set-Step '3-driver' ([ordered]@{
            MajorVersion = $drv.MajorVersion; DriverVersion = $drv.DriverVersion; InfPath = $drv.InfPath
            ConfigFile = $drv.ConfigFile; DataFile = $drv.DataFile; DependentFiles = @($drv.DependentFiles)
            PrintProcessor = $drv.PrintProcessor; Manufacturer = $drv.Manufacturer
        })
    } else { Set-Step '3-driver' 'not registered' }

    if ((Get-Printer -Name $Queue -ErrorAction SilentlyContinue).DriverName -eq $OwnDriver) {
        # 4. Capabilities and jobs.
        try {
            Add-Type -AssemblyName ReachFramework, System.Printing
            $server = New-Object System.Printing.LocalPrintServer
            $pq = $server.GetPrintQueue($Queue)
            $xml = $pq.GetPrintCapabilitiesAsXml()
            $path = Join-Path $Out 'print-capabilities.xml'
            $fs = [IO.File]::Create($path); try { $xml.CopyTo($fs) } finally { $fs.Close() }
            $caps = $pq.GetPrintCapabilities()
            $pq.Dispose(); $server.Dispose()
            Set-Step '4a-xps-capabilities' ([ordered]@{
                Sizes = @($caps.PageMediaSizeCapability | ForEach-Object { "$($_.PageMediaSizeName) $([math]::Round($_.Width / 96 * 25.4))x$([math]::Round($_.Height / 96 * 25.4))" })
                Color = @($caps.OutputColorCapability | ForEach-Object { "$_" })
                ImageableArea = $(if ($caps.PageImageableArea) { "$($caps.PageImageableArea.OriginWidth),$($caps.PageImageableArea.OriginHeight)" } else { $null })
            })
        } catch { Set-Step '4a-xps-capabilities' "error: $($_.Exception.Message)" }
        $jobs = Join-Path $Out 'jobs'
        $ErrorActionPreference = 'Continue'
        & powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -STA -File (Join-Path $In 'print-sizes.ps1') -Printer $Queue -PortFile (Join-Path $TestBase 'spool\docura-spool.ps') -OutDir $jobs 2>&1 | ForEach-Object { Write-Log "$_" }
        $ErrorActionPreference = 'Stop'
        Set-Step '4b-jobs' @(Get-ChildItem -LiteralPath $jobs -Filter *.ps -ErrorAction SilentlyContinue | ForEach-Object { "$($_.Name) $($_.Length)" })
    }

    # 5c. Repeat: nothing changes.
    Set-Step '5c-repeat' (Invoke-Setup @('-Action', 'Install', '-DriverPackage', (Join-Path $In 'printer-driver')))

    # 5d. Package update 1.0.0.0 -> 1.0.0.1.
    $r = Invoke-Setup @('-Action', 'Install', '-DriverPackage', (Join-Path $In 'printer-driver-1001'))
    $d = Get-PrinterDriver -Name $OwnDriver -ErrorAction SilentlyContinue
    $r.DriverVersion = $(if ($d) { $d.DriverVersion } else { $null })
    $r.InfPath = $(if ($d) { $d.InfPath } else { $null })
    $r.Oem = @(Get-OwnOemInfs)
    Set-Step '5d-update-1001' $r

    # 5e. Uninstall: nothing of ours stays.
    $r = Invoke-Setup @('-Action', 'Uninstall')
    $r.DriverLeft = [bool](Get-PrinterDriver -Name $OwnDriver -ErrorAction SilentlyContinue)
    $r.OemLeft = @(Get-OwnOemInfs)
    $r.TrustedLeft = Test-Trusted
    $r.PortsLeft = @(Get-PrinterPort | Where-Object Name -like "$TestBase*" | ForEach-Object Name)
    Set-Step '5e-uninstall' $r
    $Result.Outcome = 'completed'
} catch {
    Write-Log "ERROR: $($_.Exception.Message) at $($_.InvocationInfo.ScriptLineNumber)"
    $Result.Outcome = "error: $($_.Exception.Message)"
} finally {
    if ($Only -ne 'Install') { Remove-Everything }
    $Result.After = [ordered]@{
        Queue = [bool](Get-Printer -Name $Queue -ErrorAction SilentlyContinue)
        Driver = [bool](Get-PrinterDriver -Name $OwnDriver -ErrorAction SilentlyContinue)
        Oem = @(Get-OwnOemInfs)
        Trusted = Test-Trusted
        DocuraPdfPrinter = (Get-Printer -Name 'Docura PDF' -ErrorAction SilentlyContinue | Select-Object -ExpandProperty DriverName)
    }
    Remove-Item -LiteralPath $Work -Recurse -Force -ErrorAction SilentlyContinue
    $Result.Finished = (Get-Date).ToString('s')
    $Result | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath (Join-Path $Out 'result.json') -Encoding UTF8
    Write-Log "Done: $($Result.Outcome)"
}
