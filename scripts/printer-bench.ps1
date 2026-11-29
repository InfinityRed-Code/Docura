<#
  Benchmark of the virtual printer: the PostScript route (Microsoft PS Class
  Driver + Ghostscript, as shipped) against the PDF route (Microsoft Print To
  PDF + font reduction in Rust), see docs/replace-ghostscript.md.

  Creates three print queues under test names on file ports in a directory of
  its own (no admin rights needed), prints every document -Runs times to each
  and removes the queues again:

    Docura Bench PS    Microsoft PS Class Driver      -> .ps  -> Ghostscript
    Docura Bench PDF   Microsoft Print To PDF         -> .pdf -> pdf_reduce
    Docura Bench XPS   Microsoft OpenXPS Class Driver -> .oxps (no conversion;
                       shows how long printing alone takes, so the difference
                       to the other two is the time of their filters)

  Times per run, in milliseconds:
    print   the printing program hands the job over (its print call returns)
    file    ... until the port file is complete (the spooler lets go of it)
    post    Ghostscript (PS) or pdf_reduce (PDF) on that file
    total   file + post = what the user waits for

  Documents: GDI+ pages drawn here (text, fonts, photo, line drawing, mixed
  paper sizes), Word and Excel through COM when installed (-Office), and the
  PDFs of -PdfDir printed with Adobe Acrobat when installed.

  Needs: cargo build --release -p pdf_pdfa --example pdf_reduce
  Ghostscript is optional (without it the PS route has no "post" time).

  Usage (from the repository root):
    powershell -ExecutionPolicy Bypass -File scripts\printer-bench.ps1 -Runs 5 -Office -PdfDir C:\some\pdfs

  Keep this file ASCII-only (Windows PowerShell 5.1).
#>
param(
    [int] $Runs = 5,
    [switch] $Office,
    [string] $PdfDir = '',
    [string] $BaseDir = (Join-Path $env:LOCALAPPDATA 'DocuraPrinterBench'),
    [string] $OutCsv = '',
    [string[]] $Only = @()
)

$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
# -File passes "a,b" as one string.
$Only = @($Only | ForEach-Object { $_ -split ',' } | Where-Object { $_ })

$Repo      = Split-Path -Parent $PSScriptRoot
$Setup     = Join-Path $Repo 'apps\desktop-tauri\src-tauri\nsis\printer-setup.ps1'
$TestPage  = Join-Path $Repo 'apps\desktop-tauri\src-tauri\testdata\print-testpage.ps1'
$Reduce    = Join-Path $Repo 'target\release\examples\pdf_reduce.exe'
if (-not (Test-Path $Reduce)) { throw "build it first: cargo build --release -p pdf_pdfa --example pdf_reduce" }
$Gs = Get-ChildItem 'C:\Program Files\gs\*\bin\gswin64c.exe' -ErrorAction SilentlyContinue | Sort-Object FullName | Select-Object -Last 1 -ExpandProperty FullName
$Acrobat = @('C:\Program Files\Adobe\Acrobat DC\Acrobat\Acrobat.exe', 'C:\Program Files (x86)\Adobe\Acrobat Reader DC\Reader\AcroRd32.exe') | Where-Object { Test-Path $_ } | Select-Object -First 1

$Queues = @(
    @{ Key = 'PS';  Name = 'Docura Bench PS';  Dir = (Join-Path $BaseDir 'ps');  Port = 'docura-spool.ps' },
    @{ Key = 'PDF'; Name = 'Docura Bench PDF'; Dir = (Join-Path $BaseDir 'pdf'); Port = 'docura-spool.pdf' },
    @{ Key = 'XPS'; Name = 'Docura Bench XPS'; Dir = (Join-Path $BaseDir 'xps'); Port = 'docura-spool.oxps' }
)
foreach ($q in $Queues) { $q.PortPath = Join-Path (Join-Path $q.Dir 'spool') $q.Port }

function Invoke-Setup([string[]] $Arguments) {
    $out = & powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File $Setup @Arguments
    if ($LASTEXITCODE -ne 0) { throw "printer-setup.ps1 $Arguments failed: $out" }
}

function Add-Queues {
    Invoke-Setup @('-Action', 'Install', '-Mode', 'PostScript', '-PrinterName', $Queues[0].Name, '-BaseDir', $Queues[0].Dir)
    Invoke-Setup @('-Action', 'Install', '-Mode', 'Pdf', '-PrinterName', $Queues[1].Name, '-BaseDir', $Queues[1].Dir)
    $x = $Queues[2]
    New-Item -ItemType Directory -Force -Path (Split-Path $x.PortPath) | Out-Null
    if (-not (Get-PrinterPort -Name $x.PortPath -ErrorAction SilentlyContinue)) { Add-PrinterPort -Name $x.PortPath }
    if (-not (Get-Printer -Name $x.Name -ErrorAction SilentlyContinue)) { Add-Printer -Name $x.Name -DriverName 'Microsoft OpenXPS Class Driver 2' -PortName $x.PortPath }
}

function Remove-Queues {
    foreach ($q in $Queues) {
        Get-PrintJob -PrinterName $q.Name -ErrorAction SilentlyContinue | Remove-PrintJob -ErrorAction SilentlyContinue
    }
    Invoke-Setup @('-Action', 'Uninstall', '-PrinterName', $Queues[0].Name, '-BaseDir', $Queues[0].Dir)
    Invoke-Setup @('-Action', 'Uninstall', '-PrinterName', $Queues[1].Name, '-BaseDir', $Queues[1].Dir)
    $x = $Queues[2]
    if (Get-Printer -Name $x.Name -ErrorAction SilentlyContinue) { Remove-Printer -Name $x.Name }
    for ($i = 0; $i -lt 5; $i++) {
        if (-not (Get-PrinterPort -Name $x.PortPath -ErrorAction SilentlyContinue)) { break }
        try { Remove-PrinterPort -Name $x.PortPath; break } catch { Start-Sleep -Seconds 1 }
    }
}

# --- documents drawn with GDI+ ------------------------------------------------

function New-PrintDocument([string] $Printer, [string] $Job, [string] $Paper = 'A4', [bool] $Landscape = $false) {
    $doc = New-Object System.Drawing.Printing.PrintDocument
    $doc.PrinterSettings.PrinterName = $Printer
    $doc.DocumentName = $Job
    $doc.PrintController = New-Object System.Drawing.Printing.StandardPrintController
    foreach ($s in $doc.PrinterSettings.PaperSizes) {
        if ($s.PaperName -eq $Paper -or $s.Kind.ToString() -eq $Paper) { $doc.DefaultPageSettings.PaperSize = $s; break }
    }
    $doc.DefaultPageSettings.Landscape = $Landscape
    return $doc
}

$Lorem = 'Der schnelle braune Fuchs springt ueber den faulen Hund. Zahlung binnen 14 Tagen ohne Abzug, Betrag 1.234,56 EUR. '

function Print-Text([string] $Printer, [int] $PageCount, [string[]] $Fonts) {
    $doc = New-PrintDocument $Printer "Bench Text $PageCount"
    $script:n = 0
    $doc.add_PrintPage({
        param($s, $e)
        $y = 60
        for ($line = 0; $line -lt 45; $line++) {
            $font = New-Object System.Drawing.Font($Fonts[$line % $Fonts.Count], 10)
            $e.Graphics.DrawString("$($script:n + 1).$line $Lorem", $font, [System.Drawing.Brushes]::Black, 50, $y)
            $y += 22
        }
        $script:n++
        $e.HasMorePages = $script:n -lt $PageCount
    })
    $doc.Print()
}

function New-Photo {
    # A picture with smooth colour changes and noise, as a camera makes it.
    $w = 1600; $h = 1200
    $bmp = New-Object System.Drawing.Bitmap($w, $h, [System.Drawing.Imaging.PixelFormat]::Format24bppRgb)
    $data = $bmp.LockBits((New-Object System.Drawing.Rectangle(0, 0, $w, $h)), 'WriteOnly', $bmp.PixelFormat)
    $bytes = New-Object byte[] ($data.Stride * $h)
    $rnd = New-Object System.Random(7)
    for ($y = 0; $y -lt $h; $y++) {
        $row = $y * $data.Stride
        for ($x = 0; $x -lt $w; $x++) {
            $i = $row + $x * 3
            $bytes[$i]     = [byte](([int][Math]::Floor($x * 231 / $w) + $rnd.Next(24)) % 256)
            $bytes[$i + 1] = [byte](([int][Math]::Floor($y * 231 / $h) + $rnd.Next(24)) % 256)
            $bytes[$i + 2] = [byte](([int][Math]::Floor(($x + $y) * 231 / ($w + $h)) + $rnd.Next(24)) % 256)
        }
    }
    [System.Runtime.InteropServices.Marshal]::Copy($bytes, 0, $data.Scan0, $bytes.Length)
    $bmp.UnlockBits($data)
    return $bmp
}
$script:Photo = $null

function Print-Photo([string] $Printer) {
    if (-not $script:Photo) { $script:Photo = New-Photo }
    $doc = New-PrintDocument $Printer 'Bench Foto'
    $doc.add_PrintPage({
        param($s, $e)
        $e.Graphics.DrawString('Foto 1600 x 1200', (New-Object System.Drawing.Font('Arial', 12)), [System.Drawing.Brushes]::Black, 50, 40)
        $e.Graphics.DrawImage($script:Photo, 50, 80, 700, 525)
        $e.HasMorePages = $false
    })
    $doc.Print()
}

function Print-Drawing([string] $Printer) {
    # A plan-like sheet: thousands of lines and small labels on A3 landscape.
    $doc = New-PrintDocument $Printer 'Bench Zeichnung' 'A3' $true
    $doc.add_PrintPage({
        param($s, $e)
        $g = $e.Graphics
        $pen = New-Object System.Drawing.Pen([System.Drawing.Color]::Black, 0.5)
        $font = New-Object System.Drawing.Font('Arial', 5)
        $rnd = New-Object System.Random(3)
        for ($i = 0; $i -lt 5000; $i++) {
            $x = $rnd.Next(40, 1560); $y = $rnd.Next(40, 1080)
            $g.DrawLine($pen, $x, $y, $x + $rnd.Next(-60, 60), $y + $rnd.Next(-60, 60))
            if ($i % 25 -eq 0) { $g.DrawString("B$i", $font, [System.Drawing.Brushes]::Black, $x, $y) }
        }
        $e.HasMorePages = $false
    })
    $doc.Print()
}

# --- documents from other programs -------------------------------------------

$script:Word = $null; $script:WordDoc = $null
function Print-Word([string] $Printer) {
    if (-not $script:Word) {
        $script:Word = New-Object -ComObject Word.Application
        $script:Word.Visible = $false
        $script:WordDoc = $script:Word.Documents.Add()
        $sel = $script:Word.Selection
        for ($p = 1; $p -le 5; $p++) {
            $sel.Style = 'Heading 1'; $sel.TypeText("Abschnitt $p"); $sel.TypeParagraph()
            for ($i = 0; $i -lt 12; $i++) { $sel.TypeText($Lorem * 4); $sel.TypeParagraph() }
            if ($p -lt 5) { $sel.InsertBreak(7) }
        }
    }
    # Word's own printer, not the default printer of Windows.
    $wb = $script:Word.WordBasic
    [void] $wb.GetType().InvokeMember('FilePrintSetup', 'InvokeMethod', $null, $wb, @($Printer, 1), $null, $null, @('Printer', 'DoNotSetAsSysDefault'))
    $script:WordDoc.PrintOut($false)
}

$script:Excel = $null; $script:Sheet = $null
function Print-Excel([string] $Printer) {
    if (-not $script:Excel) {
        $script:Excel = New-Object -ComObject Excel.Application
        $script:Excel.Visible = $false
        $script:Excel.DisplayAlerts = $false
        $book = $script:Excel.Workbooks.Add()
        $script:Sheet = $book.Worksheets.Item(1)
        $values = New-Object 'object[,]' 200, 8
        for ($r = 0; $r -lt 200; $r++) { for ($c = 0; $c -lt 8; $c++) { $values[$r, $c] = if ($c -eq 0) { "Position $r" } else { ($r + 1) * ($c + 3) * 1.19 } } }
        $script:Sheet.Range('A1').Resize(200, 8).Value2 = $values
        $script:Sheet.Range('A1').Resize(200, 8).Borders.LineStyle = 1
    }
    $m = [Type]::Missing
    $script:Sheet.PrintOut($m, $m, 1, $false, $Printer)
}

function Close-Office {
    if ($script:WordDoc) { $script:WordDoc.Close($false) }
    if ($script:Word) { $script:Word.Quit(); [void][Runtime.InteropServices.Marshal]::ReleaseComObject($script:Word) }
    if ($script:Excel) { $script:Excel.Workbooks | ForEach-Object { $_.Close($false) }; $script:Excel.Quit(); [void][Runtime.InteropServices.Marshal]::ReleaseComObject($script:Excel) }
    $script:Word = $null; $script:Excel = $null
}

# With "Let Windows manage my default printer" the last printer used becomes
# the default, here a test queue. Windows goes back when the queue is removed;
# make sure of it.
function Restore-DefaultPrinter {
    $now = (Get-CimInstance Win32_Printer -Filter 'Default = TRUE').Name
    if ($script:DefaultPrinter -and $now -ne $script:DefaultPrinter) {
        $old = Get-CimInstance Win32_Printer | Where-Object Name -eq $script:DefaultPrinter
        if ($old) { [void](Invoke-CimMethod -InputObject $old -MethodName SetDefaultPrinter) }
        Write-Warning "default printer was '$now' after the run; set back to '$script:DefaultPrinter'"
    }
}

$script:AcrobatStarted = @()
function Print-Acrobat([string] $Printer, [string] $Pdf) {
    # /t prints with Acrobat's stored print settings and leaves it running.
    $before = @(Get-Process Acrobat, AcroRd32 -ErrorAction SilentlyContinue | ForEach-Object Id)
    Start-Process -FilePath $Acrobat -ArgumentList '/n', '/s', '/o', '/h', '/t', "`"$Pdf`"", "`"$Printer`""
    Start-Sleep -Milliseconds 300
    $script:AcrobatStarted += @(Get-Process Acrobat, AcroRd32 -ErrorAction SilentlyContinue | Where-Object { $before -notcontains $_.Id } | ForEach-Object Id)
}

function Close-Acrobat {
    # Only the processes started here.
    for ($i = 0; $i -lt 3; $i++) {
        foreach ($id in ($script:AcrobatStarted | Select-Object -Unique)) { Stop-Process -Id $id -Force -ErrorAction SilentlyContinue }
        Start-Sleep -Milliseconds 300
    }
    $script:AcrobatStarted = @()
}

# --- measuring ---------------------------------------------------------------

function Measure-Job($Queue, [scriptblock] $Print, [int] $TimeoutSec = 180) {
    $port = $Queue.PortPath
    $job = Join-Path (Split-Path $port) ('job-' + [Guid]::NewGuid().ToString('N') + [IO.Path]::GetExtension($port))
    if (Test-Path -LiteralPath $port) { Remove-Item -LiteralPath $port -Force }
    $sw = [Diagnostics.Stopwatch]::StartNew()
    & $Print $Queue.Name
    $printMs = $sw.Elapsed.TotalMilliseconds
    # Complete = the spooler closed the file: renaming works (as in the app).
    while ($true) {
        if ($sw.Elapsed.TotalSeconds -gt $TimeoutSec) { throw "no output on '$($Queue.Name)' after $TimeoutSec s" }
        if (Test-Path -LiteralPath $port) {
            try { [IO.File]::Move($port, $job); break } catch { }
        }
        Start-Sleep -Milliseconds 5
    }
    $fileMs = $sw.Elapsed.TotalMilliseconds
    $rawSize = (Get-Item -LiteralPath $job).Length
    $out = [IO.Path]::ChangeExtension($job, '.out.pdf')
    $postMs = 0.0; $outSize = $rawSize; $pages = ''
    if ($Queue.Key -eq 'PS' -and $Gs) {
        $t = [Diagnostics.Stopwatch]::StartNew()
        & $Gs -dBATCH -dNOPAUSE -dQUIET -sDEVICE=pdfwrite "-sOutputFile=$out" $job | Out-Null
        $postMs = $t.Elapsed.TotalMilliseconds
        $outSize = (Get-Item -LiteralPath $out).Length
    } elseif ($Queue.Key -eq 'PDF') {
        $t = [Diagnostics.Stopwatch]::StartNew()
        & $Reduce $job $out | Out-Null
        $postMs = $t.Elapsed.TotalMilliseconds
        $outSize = (Get-Item -LiteralPath $out).Length
    }
    $keep = Join-Path $Queue.Dir 'last'
    New-Item -ItemType Directory -Force -Path $keep | Out-Null
    $script:LastRaw = Join-Path $keep ("$($script:DocName)" + [IO.Path]::GetExtension($port))
    Move-Item -LiteralPath $job -Destination $script:LastRaw -Force
    if (Test-Path -LiteralPath $out) { Move-Item -LiteralPath $out -Destination (Join-Path $keep "$($script:DocName).pdf") -Force }
    [pscustomobject]@{ Print = $printMs; File = $fileMs; Post = $postMs; Total = $fileMs + $postMs; Raw = $rawSize; Out = $outSize }
}

function Get-Median([double[]] $v) {
    $s = $v | Sort-Object
    if ($s.Count % 2) { return $s[($s.Count - 1) / 2] }
    return ($s[$s.Count / 2 - 1] + $s[$s.Count / 2]) / 2
}

$Docs = [ordered]@{
    'text-1p-1font'   = { param($p) Print-Text $p 1 @('Arial') }
    'text-1p-6fonts'  = { param($p) Print-Text $p 1 @('Arial', 'Times New Roman', 'Segoe UI', 'Consolas', 'Calibri', 'Verdana') }
    'text-10p-1font'  = { param($p) Print-Text $p 10 @('Arial') }
    'text-10p-6fonts' = { param($p) Print-Text $p 10 @('Arial', 'Times New Roman', 'Segoe UI', 'Consolas', 'Calibri', 'Verdana') }
    'photo-a4'        = { param($p) Print-Photo $p }
    'drawing-a3'      = { param($p) Print-Drawing $p }
    'testpage-a4-a3-a0' = { param($p) & $TestPage -Printer $p -JobName 'Bench Testseite' }
}
if ($Office) {
    $Docs['word-5p'] = { param($p) Print-Word $p }
    $Docs['excel-200rows'] = { param($p) Print-Excel $p }
}
if ($PdfDir -and $Acrobat) {
    $i = 0
    foreach ($pdf in (Get-ChildItem -LiteralPath $PdfDir -Filter *.pdf | Sort-Object Length)) {
        $i++
        $path = $pdf.FullName
        $Docs["acrobat-pdf$i-$([int]($pdf.Length / 1KB))k"] = [scriptblock]::Create("param(`$p) Print-Acrobat `$p '$($path.Replace("'", "''"))'")
    }
}

$script:DefaultPrinter = (Get-CimInstance Win32_Printer -Filter 'Default = TRUE').Name
$rows = @()
try {
    Add-Queues
    # Warm-up: the first job after a queue is created loads the driver.
    foreach ($q in $Queues) { $script:DocName = 'warmup'; [void](Measure-Job $q { param($p) Print-Text $p 1 @('Arial') }) }
    foreach ($name in $Docs.Keys) {
        if ($Only.Count -and -not ($Only | Where-Object { $name -like $_ })) { continue }
        $script:DocName = $name
        foreach ($q in $Queues) {
            $samples = @()
            try {
                $count = $Runs
                if ($name -like 'acrobat-*') { $count = [Math]::Min($Runs, 3) }
                for ($r = 0; $r -lt $count; $r++) {
                    $samples += Measure-Job $q $Docs[$name]
                    if ($name -like 'acrobat-*') { Close-Acrobat }
                }
                $row = [pscustomobject]@{
                    Doc = $name; Route = $q.Key; Runs = $samples.Count
                    PrintMs = [int](Get-Median ($samples | ForEach-Object Print))
                    FileMs = [int](Get-Median ($samples | ForEach-Object File))
                    PostMs = [int](Get-Median ($samples | ForEach-Object Post))
                    TotalMs = [int](Get-Median ($samples | ForEach-Object Total))
                    TotalMin = [int](($samples | ForEach-Object Total | Measure-Object -Minimum).Minimum)
                    TotalMax = [int](($samples | ForEach-Object Total | Measure-Object -Maximum).Maximum)
                    RawKiB = [int]($samples[-1].Raw / 1KB); OutKiB = [int]($samples[-1].Out / 1KB)
                }
            } catch {
                Close-Acrobat
                Get-PrintJob -PrinterName $q.Name -ErrorAction SilentlyContinue | Remove-PrintJob -ErrorAction SilentlyContinue
                $row = [pscustomobject]@{ Doc = $name; Route = $q.Key; Runs = 0; PrintMs = -1; FileMs = -1; PostMs = -1; TotalMs = -1; TotalMin = -1; TotalMax = -1; RawKiB = -1; OutKiB = -1 }
                Write-Warning "$name on $($q.Key): $($_.Exception.Message)"
            }
            $rows += $row
            Write-Host ('{0,-24} {1,-4} print {2,6} file {3,6} post {4,5} total {5,6} ({6}-{7}) raw {8,6} KiB out {9,6} KiB' -f $row.Doc, $row.Route, $row.PrintMs, $row.FileMs, $row.PostMs, $row.TotalMs, $row.TotalMin, $row.TotalMax, $row.RawKiB, $row.OutKiB)
        }
    }
} finally {
    try { Close-Office } catch { Write-Warning $_.Exception.Message }
    Close-Acrobat
    Remove-Queues
    Restore-DefaultPrinter
}
if ($OutCsv) { $rows | Export-Csv -LiteralPath $OutCsv -NoTypeInformation -Encoding UTF8 }
Write-Host "Outputs of the last run of each document: $BaseDir\<route>\last"
