<#
  Captures the PostScript that the "Microsoft PS Class Driver" writes for a
  set of documents, as input for the built-in PostScript converter
  (crates/pdf_ps, docs/replace-ghostscript.md).

  Creates one print queue under a test name on a file port in a directory of
  its own (no admin rights needed), prints every document once, keeps the
  spool file as <OutDir>\<document>.ps and removes the queue again. The
  default printer of Windows is put back after every print job.

  Documents are GDI+ pages drawn in this process; nothing opens a window.
  -Office adds one Word and one Excel document printed through COM with the
  programs hidden (they still start in the background).

  Usage (from the repository root):
    powershell -ExecutionPolicy Bypass -File scripts\ps-capture.ps1 -OutDir C:\temp\ps
    powershell -ExecutionPolicy Bypass -File scripts\ps-capture.ps1 -OutDir C:\temp\ps -Only "text-*" -Office

  The spool files contain the fonts of this computer: do not commit them.

  Keep this file ASCII-only (Windows PowerShell 5.1).
#>
param(
    [Parameter(Mandatory = $true)] [string] $OutDir,
    [string] $BaseDir = (Join-Path $env:LOCALAPPDATA 'DocuraPsCapture'),
    [string] $PrinterName = 'Docura PS Capture',
    [string[]] $Only = @(),
    [switch] $Office,
    [string] $OtfFont = ''
)

$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
$Only = @($Only | ForEach-Object { $_ -split ',' } | Where-Object { $_ })

$Repo     = Split-Path -Parent $PSScriptRoot
$Setup    = Join-Path $Repo 'apps\desktop-tauri\src-tauri\nsis\printer-setup.ps1'
$TestPage = Join-Path $Repo 'apps\desktop-tauri\src-tauri\testdata\print-testpage.ps1'
$PortPath = Join-Path (Join-Path $BaseDir 'spool') 'docura-spool.ps'
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null

function Invoke-Setup([string[]] $Arguments) {
    $out = & powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File $Setup @Arguments
    if ($LASTEXITCODE -ne 0) { throw "printer-setup.ps1 $Arguments failed: $out" }
}

Add-Type -Namespace Docura -Name Spooler -MemberDefinition @'
[DllImport("winspool.drv", CharSet = CharSet.Unicode, SetLastError = true)]
public static extern bool GetDefaultPrinter(System.Text.StringBuilder name, ref int size);
[DllImport("winspool.drv", CharSet = CharSet.Unicode, SetLastError = true)]
public static extern bool SetDefaultPrinter(string name);
'@

function Get-DefaultPrinterName {
    $size = 512
    $name = New-Object System.Text.StringBuilder $size
    if ([Docura.Spooler]::GetDefaultPrinter($name, [ref] $size)) { return $name.ToString() }
    return ''
}

function Restore-DefaultPrinter([string] $Name) {
    if ($Name -and (Get-DefaultPrinterName) -ne $Name) { [void][Docura.Spooler]::SetDefaultPrinter($Name) }
}

function New-PrintDocument([string] $Job, [string] $Paper = 'A4', [bool] $Landscape = $false) {
    $doc = New-Object System.Drawing.Printing.PrintDocument
    $doc.PrinterSettings.PrinterName = $PrinterName
    $doc.DocumentName = $Job
    $doc.PrintController = New-Object System.Drawing.Printing.StandardPrintController
    foreach ($s in $doc.PrinterSettings.PaperSizes) {
        if ($s.PaperName -eq $Paper -or $s.Kind.ToString() -eq $Paper) { $doc.DefaultPageSettings.PaperSize = $s; break }
    }
    $doc.DefaultPageSettings.Landscape = $Landscape
    return $doc
}

function U([int[]] $Codes) { return -join ($Codes | ForEach-Object { [char]::ConvertFromUtf32($_) }) }

$Lorem = 'Der schnelle braune Fuchs springt ueber den faulen Hund. Zahlung binnen 14 Tagen ohne Abzug, Betrag 1.234,56 EUR. '
$Special = 'Gr' + (U 0xF6, 0xDF) + 'e ' + (U 0xDC) + 'bermut ' + (U 0x20AC, 0x20, 0x2030, 0x20, 0x201E) + 'Zitat' + (U 0x201C, 0x20, 0x2192, 0x20, 0x2013, 0x20, 0xA9, 0x20, 0xB5, 0x20, 0xBD) + ' fi fl ffi'

function Print-Text([int] $PageCount, [string[]] $Fonts) {
    $doc = New-PrintDocument "Capture Text $PageCount"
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

function Print-Fonts {
    # Many families, styles and sizes; characters outside Latin-1; symbol
    # fonts; East Asian, Cyrillic, Greek, Hebrew, Arabic; colour emoji;
    # rotated, scaled and coloured text.
    $doc = New-PrintDocument 'Capture Schriften'
    $doc.add_PrintPage({
        param($s, $e)
        $g = $e.Graphics
        $y = 40
        $families = 'Arial', 'Times New Roman', 'Courier New', 'Segoe UI', 'Calibri', 'Cambria', 'Consolas', 'Verdana', 'Georgia', 'Tahoma', 'Comic Sans MS', 'Impact'
        $styles = [System.Drawing.FontStyle]::Regular, [System.Drawing.FontStyle]::Bold, [System.Drawing.FontStyle]::Italic, ([System.Drawing.FontStyle]::Bold -bor [System.Drawing.FontStyle]::Italic)
        $i = 0
        foreach ($f in $families) {
            $font = New-Object System.Drawing.Font($f, 9, $styles[$i % 4])
            $g.DrawString("$f $($styles[$i % 4]): $Special 0123456789", $font, [System.Drawing.Brushes]::Black, 40, $y)
            $y += 18; $i++
        }
        foreach ($size in 4, 6, 14, 24, 48) {
            $font = New-Object System.Drawing.Font('Arial', $size)
            $g.DrawString("Arial $size pt Hamburgefonstiv", $font, [System.Drawing.Brushes]::DarkBlue, 40, $y)
            $y += $size * 1.6 + 4
        }
        $u = New-Object System.Drawing.Font('Arial', 11, ([System.Drawing.FontStyle]::Underline -bor [System.Drawing.FontStyle]::Strikeout))
        $g.DrawString('Unterstrichen und durchgestrichen', $u, [System.Drawing.Brushes]::Black, 40, $y); $y += 24
        $g.DrawString((U 0x41, 0x42, 0x61, 0x62, 0x31, 0x32), (New-Object System.Drawing.Font('Symbol', 12)), [System.Drawing.Brushes]::Black, 40, $y)
        $g.DrawString((U 0x41, 0x42, 0x61, 0x62, 0x31, 0x32), (New-Object System.Drawing.Font('Wingdings', 12)), [System.Drawing.Brushes]::Black, 200, $y); $y += 24
        $g.DrawString((U 0x65E5, 0x672C, 0x8A9E, 0x20, 0x4E2D, 0x6587, 0x20, 0xD55C, 0xAD6D, 0xC5B4), (New-Object System.Drawing.Font('Microsoft YaHei', 12)), [System.Drawing.Brushes]::Black, 40, $y); $y += 24
        $g.DrawString((U 0x420, 0x443, 0x441, 0x441, 0x43A, 0x438, 0x439, 0x20, 0x395, 0x3BB, 0x3BB, 0x3B7, 0x3BD, 0x3B9, 0x3BA, 0x3AC), (New-Object System.Drawing.Font('Times New Roman', 12)), [System.Drawing.Brushes]::Black, 40, $y); $y += 24
        $g.DrawString((U 0x5E2, 0x5D1, 0x5E8, 0x5D9, 0x5EA, 0x20, 0x627, 0x644, 0x639, 0x631, 0x628, 0x64A, 0x629), (New-Object System.Drawing.Font('Arial', 12)), [System.Drawing.Brushes]::Black, 40, $y); $y += 24
        $g.DrawString((U 0x1F600, 0x20, 0x1F680, 0x20, 0x2764), (New-Object System.Drawing.Font('Segoe UI Emoji', 16)), [System.Drawing.Brushes]::Black, 40, $y); $y += 36
        $state = $g.Save()
        $g.TranslateTransform(500, 700); $g.RotateTransform(-30)
        $g.DrawString('Gedrehter Text 30 Grad', (New-Object System.Drawing.Font('Georgia', 14)), [System.Drawing.Brushes]::Firebrick, 0, 0)
        $g.Restore($state)
        $state = $g.Save()
        $g.TranslateTransform(60, 900); $g.ScaleTransform(2.5, 0.8)
        $g.DrawString('Verzerrter Text', (New-Object System.Drawing.Font('Verdana', 10)), [System.Drawing.Brushes]::DarkGreen, 0, 0)
        $g.Restore($state)
        $semi = New-Object System.Drawing.SolidBrush([System.Drawing.Color]::FromArgb(120, 200, 0, 0))
        $g.DrawString('Halbtransparenter Text', (New-Object System.Drawing.Font('Arial', 20, [System.Drawing.FontStyle]::Bold)), $semi, 60, 960)
        $e.HasMorePages = $false
    })
    $doc.Print()
}

function Print-Vector {
    # Paths: line styles, curves, fills (non-zero and even-odd), clipping,
    # gradients, hatch and texture brushes, transparency.
    $doc = New-PrintDocument 'Capture Vektor'
    $doc.add_PrintPage({
        param($s, $e)
        $g = $e.Graphics
        $g.SmoothingMode = 'AntiAlias'
        $y = 40
        foreach ($w in 0.25, 1, 3, 8) {
            $pen = New-Object System.Drawing.Pen([System.Drawing.Color]::Black, $w)
            $g.DrawLine($pen, 40, $y, 300, $y); $y += 16
        }
        foreach ($style in 'Dash', 'Dot', 'DashDot', 'DashDotDot') {
            $pen = New-Object System.Drawing.Pen([System.Drawing.Color]::DarkRed, 2)
            $pen.DashStyle = $style
            $g.DrawLine($pen, 40, $y, 300, $y); $y += 14
        }
        $pen = New-Object System.Drawing.Pen([System.Drawing.Color]::Navy, 10)
        foreach ($join in 'Miter', 'Round', 'Bevel') {
            $pen.LineJoin = $join; $pen.StartCap = 'Round'; $pen.EndCap = 'Square'
            $g.DrawLines($pen, [System.Drawing.PointF[]] @((New-Object System.Drawing.PointF(360, $y)), (New-Object System.Drawing.PointF(420, ($y - 60))), (New-Object System.Drawing.PointF(480, $y))))
            $y += 30
        }
        $g.DrawBezier((New-Object System.Drawing.Pen([System.Drawing.Color]::Green, 2)), 40, 300, 150, 200, 250, 400, 360, 300)
        $g.DrawEllipse((New-Object System.Drawing.Pen([System.Drawing.Color]::Purple, 3)), 400, 240, 160, 100)
        $g.FillPie([System.Drawing.Brushes]::Orange, 600, 240, 120, 120, 30, 250)
        $path = New-Object System.Drawing.Drawing2D.GraphicsPath
        $path.FillMode = 'Alternate'
        $path.AddEllipse(40, 380, 160, 160); $path.AddEllipse(80, 420, 80, 80)
        $g.FillPath([System.Drawing.Brushes]::SteelBlue, $path)
        $star = New-Object System.Drawing.Drawing2D.GraphicsPath
        $star.FillMode = 'Winding'
        $pts = 0..4 | ForEach-Object { $a = (-90 + $_ * 144) * [Math]::PI / 180; New-Object System.Drawing.PointF((320 + 80 * [Math]::Cos($a)), (460 + 80 * [Math]::Sin($a))) }
        $star.AddPolygon([System.Drawing.PointF[]] $pts)
        $g.FillPath([System.Drawing.Brushes]::Gold, $star)
        $star.FillMode = 'Alternate'
        $m = New-Object System.Drawing.Drawing2D.Matrix; $m.Translate(180, 0); $star.Transform($m)
        $g.FillPath([System.Drawing.Brushes]::Crimson, $star)
        $lin = New-Object System.Drawing.Drawing2D.LinearGradientBrush((New-Object System.Drawing.Rectangle(40, 580, 300, 80)), [System.Drawing.Color]::Red, [System.Drawing.Color]::Blue, 0.0)
        $g.FillRectangle($lin, 40, 580, 300, 80)
        $diag = New-Object System.Drawing.Drawing2D.LinearGradientBrush((New-Object System.Drawing.Rectangle(360, 580, 200, 80)), [System.Drawing.Color]::Yellow, [System.Drawing.Color]::Green, 45.0)
        $g.FillRectangle($diag, 360, 580, 200, 80)
        $rp = New-Object System.Drawing.Drawing2D.GraphicsPath; $rp.AddEllipse(580, 560, 140, 120)
        $rad = New-Object System.Drawing.Drawing2D.PathGradientBrush($rp)
        $rad.CenterColor = [System.Drawing.Color]::White; $rad.SurroundColors = @([System.Drawing.Color]::DarkMagenta)
        $g.FillPath($rad, $rp)
        $hatch = New-Object System.Drawing.Drawing2D.HatchBrush('DiagonalCross', [System.Drawing.Color]::Black, [System.Drawing.Color]::LightYellow)
        $g.FillRectangle($hatch, 40, 690, 160, 80)
        $tile = New-Object System.Drawing.Bitmap(16, 16)
        $tg = [System.Drawing.Graphics]::FromImage($tile); $tg.Clear([System.Drawing.Color]::LightBlue); $tg.FillEllipse([System.Drawing.Brushes]::DarkBlue, 2, 2, 10, 10); $tg.Dispose()
        $g.FillRectangle((New-Object System.Drawing.TextureBrush($tile)), 220, 690, 160, 80)
        $state = $g.Save()
        $clip = New-Object System.Drawing.Drawing2D.GraphicsPath; $clip.AddEllipse(420, 690, 200, 100)
        $g.SetClip($clip)
        for ($i = 0; $i -lt 30; $i++) { $g.DrawLine([System.Drawing.Pens]::Black, 400 + $i * 8, 680, 440 + $i * 8, 800) }
        $g.FillRectangle((New-Object System.Drawing.SolidBrush([System.Drawing.Color]::FromArgb(90, 0, 160, 0))), 400, 720, 240, 40)
        $g.Restore($state)
        $g.FillRectangle((New-Object System.Drawing.SolidBrush([System.Drawing.Color]::FromArgb(128, 255, 0, 0))), 40, 820, 200, 120)
        $g.FillEllipse((New-Object System.Drawing.SolidBrush([System.Drawing.Color]::FromArgb(128, 0, 0, 255))), 140, 860, 200, 120)
        $g.DrawRectangle((New-Object System.Drawing.Pen([System.Drawing.Color]::FromArgb(100, 0, 0, 0), 12)), 400, 840, 200, 120)
        $e.HasMorePages = $false
    })
    $doc.Print()
}

function New-Photo([int] $w, [int] $h) {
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

function Print-Images {
    # Colour photo (also as JPEG), grey, 1 bit, indexed, with alpha channel,
    # enlarged small picture, rotated picture.
    $doc = New-PrintDocument 'Capture Bilder'
    $doc.add_PrintPage({
        param($s, $e)
        $g = $e.Graphics
        $photo = New-Photo 800 600
        $g.DrawImage($photo, 40, 40, 320, 240)
        $ms = New-Object System.IO.MemoryStream
        $photo.Save($ms, [System.Drawing.Imaging.ImageFormat]::Jpeg)
        $jpeg = [System.Drawing.Image]::FromStream($ms)
        $g.DrawImage($jpeg, 400, 40, 320, 240)
        $rect = New-Object System.Drawing.Rectangle(0, 0, 800, 600)
        $mono = $photo.Clone($rect, [System.Drawing.Imaging.PixelFormat]::Format1bppIndexed)
        $g.DrawImage($mono, 40, 300, 320, 240)
        $idx = $photo.Clone($rect, [System.Drawing.Imaging.PixelFormat]::Format8bppIndexed)
        $g.DrawImage($idx, 400, 300, 320, 240)
        $grey = New-Object System.Drawing.Bitmap(256, 64, [System.Drawing.Imaging.PixelFormat]::Format24bppRgb)
        for ($x = 0; $x -lt 256; $x++) { for ($yy = 0; $yy -lt 64; $yy++) { $grey.SetPixel($x, $yy, [System.Drawing.Color]::FromArgb($x, $x, $x)) } }
        $g.DrawImage($grey, 40, 560, 320, 80)
        $alpha = New-Object System.Drawing.Bitmap(200, 200, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
        $ag = [System.Drawing.Graphics]::FromImage($alpha)
        $ag.Clear([System.Drawing.Color]::Transparent)
        $ag.FillEllipse((New-Object System.Drawing.SolidBrush([System.Drawing.Color]::FromArgb(160, 255, 120, 0))), 10, 10, 180, 180)
        $ag.Dispose()
        $g.FillRectangle([System.Drawing.Brushes]::LightGray, 400, 560, 320, 200)
        $g.DrawString('hinter dem Bild', (New-Object System.Drawing.Font('Arial', 12)), [System.Drawing.Brushes]::Black, 420, 640)
        $g.DrawImage($alpha, 460, 560, 200, 200)
        $small = New-Object System.Drawing.Bitmap(4, 4)
        for ($x = 0; $x -lt 4; $x++) { for ($yy = 0; $yy -lt 4; $yy++) { $small.SetPixel($x, $yy, [System.Drawing.Color]::FromArgb(($x * 80), ($yy * 80), 128)) } }
        $g.InterpolationMode = 'NearestNeighbor'
        $g.DrawImage($small, 40, 660, 120, 120)
        $state = $g.Save()
        $g.TranslateTransform(300, 900); $g.RotateTransform(20)
        $g.DrawImage($photo, 0, 0, 240, 180)
        $g.Restore($state)
        $e.HasMorePages = $false
    })
    $doc.Print()
}

function Print-Drawing {
    $doc = New-PrintDocument 'Capture Zeichnung' 'A3' $true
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

function Print-Raster {
    $bmp = New-Object System.Drawing.Bitmap(4000, 2828, [System.Drawing.Imaging.PixelFormat]::Format24bppRgb)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.Clear([System.Drawing.Color]::White)
    $pen = New-Object System.Drawing.Pen([System.Drawing.Color]::Black, 2)
    $font = New-Object System.Drawing.Font('Arial', 14)
    $rnd = New-Object System.Random(5)
    for ($i = 0; $i -lt 3000; $i++) {
        $x = $rnd.Next(60, 3900); $y = $rnd.Next(60, 2760)
        $g.DrawLine($pen, $x, $y, $x + $rnd.Next(-200, 200), $y + $rnd.Next(-200, 200))
        if ($i % 40 -eq 0) { $g.DrawString("Achse $i", $font, [System.Drawing.Brushes]::Black, $x, $y) }
    }
    $g.Dispose()
    $script:Plan = $bmp
    $doc = New-PrintDocument 'Capture Plan' 'A4' $true
    $doc.add_PrintPage({
        param($s, $e)
        $e.Graphics.DrawImage($script:Plan, $e.PageBounds)
        $e.HasMorePages = $false
    })
    $doc.Print()
}

function Print-Letter {
    $doc = New-PrintDocument 'Capture: Letter/quer "Titel" (1)' 'Letter' $true
    $doc.add_PrintPage({
        param($s, $e)
        $e.Graphics.DrawString("Letter quer $Special", (New-Object System.Drawing.Font('Calibri', 18)), [System.Drawing.Brushes]::Black, 80, 80)
        $e.Graphics.DrawRectangle([System.Drawing.Pens]::Black, $e.MarginBounds)
        $e.HasMorePages = $false
    })
    $doc.Print()
}

function Print-PrivateFonts {
    # Fonts that are not installed (a program brings its own font files):
    # the bundled OFL fonts of crates/pdf_fonts.
    $pfc = New-Object System.Drawing.Text.PrivateFontCollection
    foreach ($f in 'lato\Lato-Regular.ttf', 'caveat\Caveat-Regular.ttf') { $pfc.AddFontFile((Join-Path $Repo ("crates/pdf_fonts/fonts/" + $f))) }
    $script:Pfc = $pfc
    $doc = New-PrintDocument 'Capture Private Schriften'
    $doc.add_PrintPage({
        param($s, $e)
        $y = 60
        foreach ($fam in $script:Pfc.Families) {
            $e.Graphics.DrawString("$($fam.Name): $Special 0123456789", (New-Object System.Drawing.Font($fam, 14)), [System.Drawing.Brushes]::Black, 50, $y)
            $y += 40
        }
        $e.HasMorePages = $false
    })
    $doc.Print()
}

function Print-WordOtf {
    # A font with PostScript outlines (OpenType/CFF); GDI+ cannot use these,
    # Word can. -OtfFont names an installed one.
    $word = New-Object -ComObject Word.Application
    try {
        $word.Visible = $false
        $word.DisplayAlerts = 0
        $d = $word.Documents.Add()
        $sel = $word.Selection
        $sel.Font.Name = $OtfFont
        $sel.Font.Size = 14
        $sel.TypeText("OpenType CFF: $Special 0123456789 Hamburgefonstiv"); $sel.TypeParagraph()
        $old = $word.ActivePrinter
        $word.ActivePrinter = $PrinterName
        $d.PrintOut($false)
        $word.ActivePrinter = $old
        $d.Close($false)
    } finally {
        $word.Quit()
        [void][System.Runtime.InteropServices.Marshal]::ReleaseComObject($word)
    }
}

function Print-Word {
    $word = New-Object -ComObject Word.Application
    try {
        $word.Visible = $false
        $word.DisplayAlerts = 0
        $d = $word.Documents.Add()
        $sel = $word.Selection
        $sel.Style = $d.Styles.Item(-2)
        $sel.TypeText('Capture Word ' + $Special); $sel.TypeParagraph()
        for ($i = 0; $i -lt 40; $i++) { $sel.TypeText("Absatz $i. $Lorem$Lorem"); $sel.TypeParagraph() }
        $t = $d.Tables.Add($sel.Range, 4, 3)
        $t.Borders.Enable = $true
        for ($r = 1; $r -le 4; $r++) { for ($c = 1; $c -le 3; $c++) { $t.Cell($r, $c).Range.Text = "Zelle $r/$c" } }
        $old = $word.ActivePrinter
        $word.ActivePrinter = $PrinterName
        $d.PrintOut($false)
        $word.ActivePrinter = $old
        $d.Close($false)
    } finally {
        $word.Quit()
        [void][System.Runtime.InteropServices.Marshal]::ReleaseComObject($word)
    }
}

function Print-Excel {
    $xl = New-Object -ComObject Excel.Application
    try {
        $xl.Visible = $false
        $xl.DisplayAlerts = $false
        $wb = $xl.Workbooks.Add()
        $ws = $wb.Worksheets.Item(1)
        for ($r = 1; $r -le 60; $r++) {
            for ($c = 1; $c -le 6; $c++) { $ws.Cells.Item($r, $c).Formula = if ($r -eq 1) { "Spalte $c" } elseif ($c -eq 1) { "Zeile $r" } else { ($r * $c * 1.25).ToString([Globalization.CultureInfo]::InvariantCulture) } }
        }
        $ws.Range('A1:F1').Font.Bold = $true
        $ws.Range('A1:F1').Interior.Color = 0xE0C080
        $ws.Range('A1:F60').Borders.LineStyle = 1
        $chart = $ws.Shapes.AddChart2(201, 51, 360, 20, 300, 200)
        $chart.Chart.SetSourceData($ws.Range('A1:C12'))
        $ws.PrintOut(1, 1, 1, $false, $PrinterName)
        $wb.Close($false)
    } finally {
        $xl.Quit()
        [void][System.Runtime.InteropServices.Marshal]::ReleaseComObject($xl)
    }
}

function Save-Job([string] $Name, [scriptblock] $Print, [int] $TimeoutSec = 180) {
    if (Test-Path -LiteralPath $PortPath) { Remove-Item -LiteralPath $PortPath -Force }
    $sw = [Diagnostics.Stopwatch]::StartNew()
    try { & $Print } finally { Restore-DefaultPrinter $script:DefaultPrinter }
    $target = Join-Path $OutDir "$Name.ps"
    while ($true) {
        if ($sw.Elapsed.TotalSeconds -gt $TimeoutSec) { throw "no output for '$Name' after $TimeoutSec s" }
        if (Test-Path -LiteralPath $PortPath) {
            try { Move-Item -LiteralPath $PortPath -Destination $target -Force; break } catch { }
        }
        Start-Sleep -Milliseconds 20
    }
    # The spooler may start the next job of the queue right away; one job at
    # a time here, so wait until the queue is empty.
    while (Get-PrintJob -PrinterName $PrinterName -ErrorAction SilentlyContinue) { Start-Sleep -Milliseconds 100 }
    Write-Host ('{0,-24} {1,8} KiB' -f $Name, [int]((Get-Item -LiteralPath $target).Length / 1KB))
}

$Docs = [ordered]@{
    'text-1p-1font'  = { Print-Text 1 @('Arial') }
    'text-3p-6fonts' = { Print-Text 3 @('Arial', 'Times New Roman', 'Segoe UI', 'Consolas', 'Calibri', 'Verdana') }
    'fonts'          = { Print-Fonts }
    'vector'         = { Print-Vector }
    'images'         = { Print-Images }
    'drawing-a3'     = { Print-Drawing }
    'raster-plan'    = { Print-Raster }
    'letter-landscape' = { Print-Letter }
    'fonts-private'  = { Print-PrivateFonts }
    'testpage-a4-a3-a0' = { & powershell.exe -NoProfile -ExecutionPolicy Bypass -File $TestPage -Printer $PrinterName -JobName 'Capture Testseite' | Out-Null }
}
if ($Office) {
    $Docs['office-word'] = { Print-Word }
    $Docs['office-excel'] = { Print-Excel }
    if ($OtfFont) { $Docs['office-word-otf'] = { Print-WordOtf } }
}

$script:DefaultPrinter = Get-DefaultPrinterName
try {
    Invoke-Setup @('-Action', 'Install', '-Mode', 'PostScript', '-PrinterName', $PrinterName, '-BaseDir', $BaseDir)
    foreach ($name in $Docs.Keys) {
        if ($Only.Count -and -not ($Only | Where-Object { $name -like $_ })) { continue }
        try { Save-Job $name $Docs[$name] } catch {
            Get-PrintJob -PrinterName $PrinterName -ErrorAction SilentlyContinue | Remove-PrintJob -ErrorAction SilentlyContinue
            Write-Warning "${name}: $($_.Exception.Message)"
        }
    }
} finally {
    Get-PrintJob -PrinterName $PrinterName -ErrorAction SilentlyContinue | Remove-PrintJob -ErrorAction SilentlyContinue
    Invoke-Setup @('-Action', 'Uninstall', '-PrinterName', $PrinterName, '-BaseDir', $BaseDir)
    Restore-DefaultPrinter $script:DefaultPrinter
}
Write-Host "Spool files: $OutDir"
