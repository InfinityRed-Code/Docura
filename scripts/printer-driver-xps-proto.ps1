<#
  Prototype for issue #50: install or remove the XPS prototype driver
  packages (GPD with free paper sizes, empty filter pipeline, so the job
  reaches the port as XPS). Built by build-printer-driver.ps1 into
    target\printer-driver-xps     "Docura XPS Test"   (StdNames, rcNameID)
    target\printer-driver-xps-b   "Docura XPS Test B" (plain names, like
                                   Microsoft's unisharev4.gpd)
  Needs administrator rights (driver store); test queues are added
  afterwards without rights (Add-Printer with the installed driver).

    Start-Process powershell.exe -Verb RunAs -Wait -ArgumentList '-NoProfile -ExecutionPolicy Bypass -File scripts\printer-driver-xps-proto.ps1 -Action Install -Hashes <dir/file=sha256;...> -Log <file>'

  Inputs are copied to an admin-only folder and used only if their SHA-256
  matches -Hashes. The signer must already be trusted (an installed Docura
  PDF 1.8 put it into LocalMachine\TrustedPublisher); nothing here changes
  the certificate stores. Each package is handled on its own: one that
  fails does not stop the other.

  Keep this file ASCII-only.
#>
param(
    [ValidateSet('Install', 'Uninstall')] [string] $Action = 'Install',
    [string] $Hashes = '',
    [Parameter(Mandatory = $true)] [string] $Log,
    # Install only these variants (v1 ... v4); default all.
    [string[]] $Only = @(),
    # Before installing: remove every prototype driver not being installed
    # and the forms earlier variants registered with broken names
    # (printer-forms.ps1, copied and checked like the packages).
    [switch] $Cleanup,
    # Forms to remove by name in the cleanup (left by earlier variants).
    [string[]] $RemoveForms = @()
)
$ErrorActionPreference = 'Stop'
$Repo = Split-Path -Parent $PSScriptRoot
$Work = Join-Path $env:ProgramData 'DocuraXpsProto'
$Packages = @(
    @{ Dir = 'printer-driver-xps-v1'; Inf = 'docuraxpsv1.inf'; Driver = 'Docura XPS Test V1' },
    @{ Dir = 'printer-driver-xps-v2'; Inf = 'docuraxpsv2.inf'; Driver = 'Docura XPS Test V2' },
    @{ Dir = 'printer-driver-xps-v3'; Inf = 'docuraxpsv3.inf'; Driver = 'Docura XPS Test V3' },
    @{ Dir = 'printer-driver-xps-v4'; Inf = 'docuraxpsv4.inf'; Driver = 'Docura XPS Test V4' },
    @{ Dir = 'printer-driver-xps-v5'; Inf = 'docuraxpsv5.inf'; Driver = 'Docura XPS Test V5' }
)
$All = $Packages
if ($Only.Count) { $Packages = @($Packages | Where-Object { $Only -contains ($_.Dir -replace '^printer-driver-xps-', '') }) }

function Write-Log([string] $m) { $l = '{0:HH:mm:ss} {1}' -f (Get-Date), $m; Write-Host $l; Add-Content -LiteralPath $Log -Value $l -Encoding UTF8 }

Add-Type -Namespace DocuraXps -Name Native -MemberDefinition @'
[DllImport("setupapi.dll", SetLastError = true)]
public static extern bool SetupSetNonInteractiveMode(bool nonInteractive);
[DllImport("setupapi.dll", CharSet = CharSet.Unicode, SetLastError = true)]
public static extern bool SetupCopyOEMInfW(string source, string mediaRoot, int mediaType, int style,
    System.Text.StringBuilder dest, int destSize, IntPtr required, IntPtr component);
'@

$failed = 0
try {
    if ($Action -eq 'Install') {
        Remove-Item -LiteralPath $Work -Recurse -Force -ErrorAction SilentlyContinue
        New-Item -ItemType Directory -Force -Path $Work | Out-Null
        & icacls.exe $Work /inheritance:r /grant:r '*S-1-5-32-544:(OI)(CI)F' '*S-1-5-18:(OI)(CI)F' | Out-Null
        $want = @{}
        foreach ($pair in $Hashes -split ';') { if ($pair) { $k, $v = $pair -split '=', 2; $want[$k] = $v.ToUpper() } }
        $count = 0
        foreach ($p in $Packages) {
            $to = Join-Path $Work $p.Dir
            New-Item -ItemType Directory -Force -Path $to | Out-Null
            Copy-Item -Path (Join-Path $Repo "target\$($p.Dir)\*") -Destination $to -Exclude '*.cdf'
            foreach ($f in Get-ChildItem -LiteralPath $to -File) {
                $count++
                if ($want["$($p.Dir)/$($f.Name)"] -ne (Get-FileHash -LiteralPath $f.FullName -Algorithm SHA256).Hash) { throw "hash mismatch: $($p.Dir)/$($f.Name)" }
            }
        }
        if ($Cleanup) {
            Copy-Item -LiteralPath (Join-Path $Repo 'scripts\printer-forms.ps1') -Destination $Work
            $count++
            if ($want['printer-forms.ps1'] -ne (Get-FileHash -LiteralPath (Join-Path $Work 'printer-forms.ps1') -Algorithm SHA256).Hash) { throw 'hash mismatch: printer-forms.ps1' }
        }
        if ($count -ne $want.Count) { throw "expected $($want.Count) files, found $count" }
        Write-Log "inputs ok ($count files)"

        if ($Cleanup) {
            $keep = $Packages | ForEach-Object { $_.Driver }
            foreach ($p in $All | Where-Object { $keep -notcontains $_.Driver }) {
                if (Get-Printer | Where-Object DriverName -eq $p.Driver) { Write-Log "$($p.Driver): a printer still uses it, stays"; continue }
                if (Get-PrinterDriver -Name $p.Driver -ErrorAction SilentlyContinue) { Remove-PrinterDriver -Name $p.Driver; Write-Log "$($p.Driver): driver removed" }
            }
            $keepInf = $Packages | ForEach-Object { $_.Inf }
            foreach ($d in Get-WindowsDriver -Online | Where-Object { $_.OriginalFileName -match '\\docuraxps(b|v\d)?\.inf$' -and $keepInf -notcontains (Split-Path -Leaf $_.OriginalFileName) }) {
                & pnputil.exe /delete-driver $d.Driver | Out-Null
                Write-Log "removed package $($d.Driver) $(Split-Path -Leaf $d.OriginalFileName) (exit $LASTEXITCODE)"
            }
            & powershell.exe -NoProfile -ExecutionPolicy Bypass -File (Join-Path $Work 'printer-forms.ps1') -RemoveBroken -Remove $RemoveForms -Log $Log | Out-Null
        }

        foreach ($p in $Packages) {
            try {
                [void][DocuraXps.Native]::SetupSetNonInteractiveMode($true)
                $dest = New-Object System.Text.StringBuilder 520
                $ok = [DocuraXps.Native]::SetupCopyOEMInfW((Join-Path (Join-Path $Work $p.Dir) $p.Inf), $null, 1, 0, $dest, 520, [IntPtr]::Zero, [IntPtr]::Zero)
                $err = [Runtime.InteropServices.Marshal]::GetLastWin32Error()
                [void][DocuraXps.Native]::SetupSetNonInteractiveMode($false)
                if (-not $ok) { throw ('import refused: 0x{0:X8}' -f $err) }
                Write-Log "$($p.Driver): package in driver store: $dest"
                Add-PrinterDriver -Name $p.Driver
                $d = Get-PrinterDriver -Name $p.Driver
                Write-Log "$($p.Driver): registered, data $($d.DataFile), dependent $(($d.DependentFiles | Split-Path -Leaf) -join ', ')"
            } catch {
                $failed++
                Write-Log "$($p.Driver): ERROR: $($_.Exception.Message)"
            }
        }
    } else {
        foreach ($p in $Packages) {
            if (Get-Printer | Where-Object DriverName -eq $p.Driver) { Write-Log "$($p.Driver): a printer still uses it, skipped"; $failed++; continue }
            Remove-PrinterDriver -Name $p.Driver -ErrorAction SilentlyContinue
        }
        foreach ($d in Get-WindowsDriver -Online | Where-Object { $_.OriginalFileName -match '\\docuraxps(b|v\d)?\.inf$' }) {
            & pnputil.exe /delete-driver $d.Driver /force | Out-Null
            Write-Log "removed $($d.Driver) $($d.OriginalFileName | Split-Path -Leaf) (exit $LASTEXITCODE)"
        }
        Remove-Item -LiteralPath $Work -Recurse -Force -ErrorAction SilentlyContinue
    }
    Write-Log "done ($failed failed)"
} catch {
    Write-Log "ERROR: $($_.Exception.Message)"
    exit 1
}
if ($failed) { exit 2 }
