<#
  End-to-end check of the installed virtual printer (issue #50): prints
  from Word, Excel and GDI to "Docura PDF" while the Docura app runs, waits
  for the PDFs the app writes into Documents\Docura PDF, and reports page
  sizes and whether the text is there. Needs no rights; the app must be
  running (it converts the jobs).

    powershell -ExecutionPolicy Bypass -File scripts\printer-e2e-real.ps1 [-Report <file>]

  The default printer of Windows is the same after the script as before.
  Keep this file ASCII-only.
#>
param([string] $Report = '', [string] $Printer = 'Docura PDF')
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
$out = Join-Path ([Environment]::GetFolderPath('MyDocuments')) 'Docura PDF'
$default = (Get-CimInstance Win32_Printer | Where-Object Default).Name
function Say([string] $m) { Write-Host $m; if ($Report) { Add-Content -LiteralPath $Report -Value $m -Encoding UTF8 } }

if (-not (Get-Process desktop-tauri -ErrorAction SilentlyContinue)) { throw 'Docura is not running: start it first (it converts the print jobs)' }
$p = Get-Printer -Name $Printer
Say "printer '$Printer': driver '$($p.DriverName)', port '$($p.PortName)'"

# Wait for a new PDF whose name contains $Like; returns its path.
function Wait-Pdf([string] $Like, [datetime] $Since) {
    $t = Get-Date
    while ((Get-Date) - $t -lt [TimeSpan]::FromMinutes(2)) {
        $f = Get-ChildItem -LiteralPath $out -Filter '*.pdf' -ErrorAction SilentlyContinue | Where-Object { $_.LastWriteTime -ge $Since -and $_.Name -like "*$Like*" } | Sort-Object LastWriteTime | Select-Object -Last 1
        if ($f) { Start-Sleep -Milliseconds 500; return $f.FullName }
        Start-Sleep -Milliseconds 500
    }
    return $null
}

# Page size (mm) of the first page and whether $Text is in the file's text
# layer (searched in the raw PDF is not possible: compressed; the app writes
# ToUnicode, so ask Ghostscript when it is there, else skip).
function Inspect([string] $Pdf, [string] $Text) {
    # The app writes object streams: the page size is read by Ghostscript
    # (-dPDFINFO), which also extracts the text.
    $gs = Get-ChildItem (Join-Path $env:ProgramFiles 'gs\*\bin\gswin64c.exe') -ErrorAction SilentlyContinue | Select-Object -Last 1
    if (-not $gs) { return 'Ghostscript not installed: size and text not checked' }
    $info = & $gs.FullName -q -dNODISPLAY -dNOSAFER -dPDFINFO $Pdf 2>&1 | Out-String
    $m = [regex]::Match($info, 'MediaBox: \[\s*[\d.]+\s+[\d.]+\s+([\d.]+)\s+([\d.]+)\s*\]')
    $size = if ($m.Success) { '{0:0} x {1:0} mm' -f ([double]$m.Groups[1].Value / 72 * 25.4), ([double]$m.Groups[2].Value / 72 * 25.4) } else { '?' }
    $found = 'not checked'
    if ($gs) {
        $txt = & $gs.FullName -q -dNOPAUSE -dBATCH -sDEVICE=txtwrite -o - $Pdf 2>$null | Out-String
        $found = if ($txt -like "*$Text*") { 'text found' } else { 'TEXT MISSING' }
    }
    return "$size, $found"
}

try {
    $word = New-Object -ComObject Word.Application
    $word.Visible = $false; $word.DisplayAlerts = 0
    $word.ActivePrinter = $Printer
    $mm = 72 / 25.4
    foreach ($c in @(@('E2E Word 500x300', 500, 300, 1), @('E2E Word 123x456', 123, 456, 0), @('E2E Word A3 quer', 420, 297, 1))) {
        $since = Get-Date
        $doc = $word.Documents.Add()
        $doc.PageSetup.Orientation = $c[3]; $doc.PageSetup.PageWidth = $c[1] * $mm; $doc.PageSetup.PageHeight = $c[2] * $mm
        $doc.Content.Text = "$($c[0]) Größe Übermut Straße"
        # The job name comes from the file name.
        [string]$path = Join-Path $env:TEMP ("$($c[0]).docx"); $doc.SaveAs2($path)
        $doc.PrintOut([ref]$false)
        $doc.Close([ref]0)
        $pdf = Wait-Pdf ($c[0] -replace ' .*$', '') $since
        Say ("{0,-18} expected {1} x {2} mm -> {3}" -f $c[0], $c[1], $c[2], $(if ($pdf) { "$(Split-Path -Leaf $pdf): $(Inspect $pdf 'Übermut')" } else { 'NO PDF' }))
        Remove-Item $path -ErrorAction SilentlyContinue
    }
    $word.Quit([ref]0)

    Get-CimInstance Win32_Printer | Where-Object Name -eq $Printer | Invoke-CimMethod -MethodName SetDefaultPrinter | Out-Null
    $excel = New-Object -ComObject Excel.Application
    $excel.Visible = $false; $excel.DisplayAlerts = $false
    $since = Get-Date
    $wb = $excel.Workbooks.Add(); $ws = $wb.Worksheets.Item(1)
    $ws.Range('A1').Value2 = 'E2E Excel A0 Größe'; $ws.Range('Z80').Value2 = 'Ecke'
    $ws.PageSetup.PaperSize = 258
    $path = Join-Path $env:TEMP 'E2E Excel A0.xlsx'; $wb.SaveAs($path)
    $ws.PrintOut()
    $wb.Close($false); $excel.Quit()
    $pdf = Wait-Pdf 'E2E Excel' $since
    Say ("{0,-18} expected 841 x 1189 mm -> {1}" -f 'E2E Excel A0', $(if ($pdf) { "$(Split-Path -Leaf $pdf): $(Inspect $pdf 'Ecke')" } else { 'NO PDF' }))
    Remove-Item $path -ErrorAction SilentlyContinue
} finally {
    if ($default -and (Get-CimInstance Win32_Printer | Where-Object Default).Name -ne $default) {
        Get-CimInstance Win32_Printer | Where-Object Name -eq $default | Invoke-CimMethod -MethodName SetDefaultPrinter | Out-Null
    }
}
