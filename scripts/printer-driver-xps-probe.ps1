<#
  Prototype for issue #50, no rights needed: for each installed XPS
  prototype driver, add a queue on a file port, print from Word/Excel
  (testdata\print-office.ps1) and GDI/XPS (testdata\print-sizes.ps1), and
  report the page sizes of every job as the XPS file says them
  (FixedPage Width/Height, 1/96 in). Removes the queues again.

    powershell -ExecutionPolicy Bypass -File scripts\printer-driver-xps-probe.ps1 -OutDir <dir>

  Writes <OutDir>\<driver>\<job>.xps and <OutDir>\probe.txt.
  Keep this file ASCII-only.
#>
param(
    [Parameter(Mandatory = $true)] [string] $OutDir,
    [string[]] $Drivers = @('Docura XPS Test', 'Docura XPS Test B')
)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing, System.IO.Compression.FileSystem
$Repo = Split-Path -Parent $PSScriptRoot
$Testdata = Join-Path $Repo 'apps\desktop-tauri\src-tauri\testdata'
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$Report = Join-Path $OutDir 'probe.txt'
function Out-Report([string] $m) { Write-Host $m; Add-Content -LiteralPath $Report -Value $m -Encoding UTF8 }

# Page sizes of an XPS job: "w x h mm" per FixedPage.
function Get-XpsPages([string] $Path) {
    $sizes = @()
    $zip = [IO.Compression.ZipFile]::OpenRead($Path)
    try {
        foreach ($e in $zip.Entries | Where-Object { $_.FullName -like '*.fpage' } | Sort-Object FullName) {
            $r = New-Object IO.StreamReader($e.Open())
            try { $head = $r.ReadToEnd() } finally { $r.Close() }
            $w = [regex]::Match($head, '<FixedPage[^>]*\sWidth="([\d.]+)"').Groups[1].Value
            $h = [regex]::Match($head, '<FixedPage[^>]*\sHeight="([\d.]+)"').Groups[1].Value
            $sizes += '{0:0.#} x {1:0.#} mm' -f ([double]$w / 96 * 25.4), ([double]$h / 96 * 25.4)
        }
    } finally { $zip.Dispose() }
    return $sizes
}

foreach ($driver in $Drivers) {
    if (-not (Get-PrinterDriver -Name $driver -ErrorAction SilentlyContinue)) { Out-Report "$driver : not installed"; continue }
    $base = Join-Path $env:LOCALAPPDATA ("DocuraXpsProbe\" + ($driver -replace '\W', ''))
    New-Item -ItemType Directory -Force -Path $base | Out-Null
    $port = Join-Path $base 'spool.xps'
    $queue = "$driver Queue"
    try {
        if (-not (Get-PrinterPort -Name $port -ErrorAction SilentlyContinue)) { Add-PrinterPort -Name $port }
        if (-not (Get-Printer -Name $queue -ErrorAction SilentlyContinue)) { Add-Printer -Name $queue -DriverName $driver -PortName $port }
    } catch {
        Out-Report "$driver : queue not added: $($_.Exception.Message) $($_.FullyQualifiedErrorId)"
        continue
    }
    Out-Report "== $driver"
    $ps = New-Object System.Drawing.Printing.PrinterSettings
    $ps.PrinterName = $queue
    Out-Report ("papers: " + (($ps.PaperSizes | ForEach-Object { "$($_.PaperName)($($_.RawKind)) $($_.Width)x$($_.Height)" }) -join '; '))
    $dir = Join-Path $OutDir ($driver -replace '\W', '')
    & powershell.exe -NoProfile -ExecutionPolicy Bypass -File (Join-Path $Testdata 'print-office.ps1') -Printer $queue -PortFile $port -OutDir $dir 2>&1 | ForEach-Object { Write-Host "$_" }
    & powershell.exe -NoProfile -ExecutionPolicy Bypass -STA -File (Join-Path $Testdata 'print-sizes.ps1') -Printer $queue -PortFile $port -OutDir $dir 2>&1 | ForEach-Object { Write-Host "$_" }
    foreach ($f in Get-ChildItem -LiteralPath $dir -Filter '*.ps' -ErrorAction SilentlyContinue) {
        # The test scripts name the jobs .ps; here they are XPS.
        $x = [IO.Path]::ChangeExtension($f.FullName, '.xps')
        Move-Item -LiteralPath $f.FullName -Destination $x -Force
        try { Out-Report ("{0,-26} {1}" -f $f.BaseName, ((Get-XpsPages $x) -join ', ')) }
        catch { Out-Report ("{0,-26} not XPS: {1}" -f $f.BaseName, $_.Exception.Message) }
    }
    Remove-Printer -Name $queue -ErrorAction SilentlyContinue
    Start-Sleep -Seconds 1
    Remove-PrinterPort -Name $port -ErrorAction SilentlyContinue
}
