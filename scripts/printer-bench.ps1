<#
  Benchmark of the two PostScript converters of the virtual printer: the
  built-in one (crate pdf_ps) against Ghostscript, on the same spool files.

  Nothing is printed and no window opens: the script reads PostScript files
  the printer driver wrote earlier (capture them with scripts\ps-capture.ps1)
  and converts each with both converters.

    mise run printer-bench -- -Corpus C:\temp\ps
    mise run printer-bench -- -Corpus C:\temp\ps -Runs 9 -Markdown bench.md

  Per file:
    Ghostscript   median wall time of `gswin64c -sDEVICE=pdfwrite` over -Runs
                  runs (one process per job, as the app starts it), size of
                  its PDF
    built-in      time of the first conversion in a fresh process (includes
                  reading the font directories, which the app does once), the
                  median of the following conversions, size of its PDF
    final         size of both PDFs after the post-processing the app applies
                  to either (pdf_pdfa::reduce: fonts, document information)

  Needs the release builds of the examples ps2pdf and pdf_reduce (the mise
  task builds them). Without Ghostscript only the built-in columns are
  filled.

  Keep this file ASCII-only: Windows PowerShell 5.1 reads BOM-less scripts in
  the ANSI code page.
#>
param(
    [Parameter(Mandatory = $true)] [string] $Corpus,
    [int] $Runs = 5,
    [string] $OutDir = (Join-Path $env:TEMP 'docura-printer-bench'),
    [string] $Markdown = '',
    [string] $Ghostscript = ''
)

$ErrorActionPreference = 'Stop'
$Repo    = Split-Path -Parent $PSScriptRoot
$Ps2Pdf  = Join-Path $Repo 'target\release\examples\ps2pdf.exe'
$Reduce  = Join-Path $Repo 'target\release\examples\pdf_reduce.exe'
foreach ($exe in @($Ps2Pdf, $Reduce)) {
    if (-not (Test-Path -LiteralPath $exe)) { throw "$exe is missing: run 'mise run printer-bench' or build the examples ps2pdf (pdf_ps) and pdf_reduce (pdf_pdfa) in release mode" }
}

if (-not $Ghostscript) {
    $Ghostscript = Get-ChildItem (Join-Path $env:ProgramFiles 'gs\*\bin\gswin64c.exe') -ErrorAction SilentlyContinue |
        Sort-Object FullName | Select-Object -Last 1 -ExpandProperty FullName
}
if ($Ghostscript -and -not (Test-Path -LiteralPath $Ghostscript)) { throw "Ghostscript not found: $Ghostscript" }

$files = @(Get-ChildItem -LiteralPath $Corpus -Filter '*.ps' | Sort-Object Name)
if (-not $files.Count) { throw "no .ps files in $Corpus" }
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null

function Get-Median([double[]] $Values) {
    $sorted = @($Values | Sort-Object)
    return $sorted[[int][math]::Floor($sorted.Count / 2)]
}

function Get-Size([string] $Path) {
    if (Test-Path -LiteralPath $Path) { return (Get-Item -LiteralPath $Path).Length }
    return 0
}

function Invoke-Reduce([string] $In, [string] $Out) {
    if (-not (Test-Path -LiteralPath $In)) { return 0 }
    & $Reduce $In $Out | Out-Null
    if ($LASTEXITCODE -ne 0) { return 0 }
    return Get-Size $Out
}

$rows = foreach ($f in $files) {
    $name = $f.BaseName
    $ours = Join-Path $OutDir "$name.builtin.pdf"
    $gs   = Join-Path $OutDir "$name.gs.pdf"
    Remove-Item -LiteralPath $ours, $gs -Force -ErrorAction SilentlyContinue

    $line = & $Ps2Pdf --bench $Runs $f.FullName $ours
    $ok = $LASTEXITCODE -eq 0
    $parts = "$line".Trim() -split ' '
    $row = [ordered]@{
        File = $name
        'PS KB' = [math]::Round($f.Length / 1KB)
        Pages = if ($ok) { [int]$parts[0] } else { 0 }
        'GS ms' = ''
        'Built-in first ms' = if ($ok) { [math]::Round([double]::Parse($parts[2], [cultureinfo]::InvariantCulture)) } else { 'failed' }
        'Built-in ms' = if ($ok) { [math]::Round([double]::Parse($parts[3], [cultureinfo]::InvariantCulture)) } else { 'failed' }
        'GS KB' = ''
        'Built-in KB' = if ($ok) { [math]::Round((Get-Size $ours) / 1KB) } else { '' }
        'GS final KB' = ''
        'Built-in final KB' = if ($ok) { [math]::Round((Invoke-Reduce $ours (Join-Path $OutDir "$name.builtin.final.pdf")) / 1KB) } else { '' }
    }
    if (-not $ok) { Write-Warning "${name}: built-in converter failed: $line" }
    if ($Ghostscript) {
        $times = foreach ($i in 1..$Runs) {
            $sw = [Diagnostics.Stopwatch]::StartNew()
            & $Ghostscript -dBATCH -dNOPAUSE -dQUIET -sDEVICE=pdfwrite "-sOutputFile=$gs" $f.FullName 2>&1 | Out-Null
            $sw.Stop()
            $sw.Elapsed.TotalMilliseconds
        }
        $row['GS ms'] = [math]::Round((Get-Median $times))
        $row['GS KB'] = [math]::Round((Get-Size $gs) / 1KB)
        $row['GS final KB'] = [math]::Round((Invoke-Reduce $gs (Join-Path $OutDir "$name.gs.final.pdf")) / 1KB)
    }
    [pscustomobject]$row
}

$rows | Format-Table -AutoSize | Out-String -Width 220 | Write-Host

$cols = @($rows[0].PSObject.Properties.Name)
$md = @()
$md += '| ' + ($cols -join ' | ') + ' |'
$md += '|' + (($cols | ForEach-Object { if ($_ -eq 'File') { '---' } else { '---:' } }) -join '|') + '|'
foreach ($r in $rows) { $md += '| ' + (($cols | ForEach-Object { $r.$_ }) -join ' | ') + ' |' }
if ($Markdown) {
    Set-Content -LiteralPath $Markdown -Value $md -Encoding UTF8
    Write-Host "Markdown table: $Markdown"
} else {
    $md | Write-Host
}
$gsVersion = if ($Ghostscript) { (& $Ghostscript --version) } else { 'not installed' }
Write-Host "Ghostscript: $gsVersion; runs per file: $Runs; outputs: $OutDir"
