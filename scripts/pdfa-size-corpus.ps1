# Builds a corpus of ordinary PDFs for the PDF/A size comparison
# (`mise run pdfa-size`): the kind of files people really convert.
#
#   Word        letter, long report (tagged, bookmarks), report with photos
#               (print quality and "minimum size")
#   Excel       long table, table with chart
#   PowerPoint  slides with photos
#   Edge        a web page printed to PDF (headless)
#   Scanner     text pages as JPEG (what a scanner writes), photos as JPEG
#   Ghostscript the manuals and examples a local installation ships
#               (LaTeX/Sphinx and Illustrator output)
#
# Everything is generated from text in this script and from the wallpapers
# Windows ships, so no private document is needed. A producer that is not
# installed is skipped with a note. Nothing is written outside -OutDir.
#
#   powershell -NoProfile -ExecutionPolicy Bypass -File scripts/pdfa-size-corpus.ps1 [-OutDir dir] [-Force]
[CmdletBinding()]
param(
    [string] $OutDir = '',
    # Rebuild files that already exist.
    [switch] $Force
)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
if (-not $OutDir) { $OutDir = Join-Path $root 'target\pdfa-size\corpus' }
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$OutDir = (Resolve-Path -LiteralPath $OutDir).Path
$work = Join-Path $OutDir '_work'
New-Item -ItemType Directory -Force -Path $work | Out-Null

$photos = @(Get-ChildItem 'C:\Windows\Web\Wallpaper' -Recurse -Filter *.jpg -ErrorAction SilentlyContinue |
    Where-Object { $_.Length -gt 200kb } | Sort-Object FullName | Select-Object -First 6 | ForEach-Object FullName)

$sentences = @(
    'The quarterly figures show a steady rise in incoming orders across all regions.',
    'Delivery times were shortened by reorganising the warehouse and the picking routes.',
    'Customers asked most often for longer support hours and a simpler return process.',
    'The new accounting module replaces three spreadsheets that were kept by hand.',
    'Training for the field staff starts in the second week and takes four days.',
    'All contracts signed before the first of January keep their previous conditions.',
    'A review of the suppliers found two whose prices no longer match the market.',
    'The project plan assumes that the test system is available without interruption.',
    'Open items are discussed every Monday and recorded in the shared task list.',
    'Costs for travel and accommodation stayed below the budget for the third year.'
)
function Get-Paragraph([int] $seed, [int] $count) {
    $s = for ($i = 0; $i -lt $count; $i++) { $sentences[($seed * 7 + $i * 3) % $sentences.Count] }
    $s -join ' '
}
function Need([string] $name) {
    $p = Join-Path $OutDir $name
    if ((Test-Path -LiteralPath $p) -and -not $Force) { return $null }
    Remove-Item -LiteralPath $p -ErrorAction SilentlyContinue
    $p
}
function Step([string] $what, [scriptblock] $body) {
    try { & $body } catch { Write-Warning "$what skipped: $($_.Exception.Message)" }
}

# ------------------------------------------------------------------ Word
# ExportAsFixedFormat: format 17 = PDF; optimize 0 = print, 1 = minimum
# size; bookmarks 1 = from headings.
function Export-Word($doc, [string] $out, [int] $optimize, [int] $bookmarks, [bool] $tags) {
    $doc.ExportAsFixedFormat($out, 17, $false, $optimize, 0, 1, 1, 0, $true, $true, $bookmarks, $tags, $true, $false)
}
function Add-Report($word, $doc, [int] $chapters, [bool] $withPhotos) {
    $sel = $word.Selection
    for ($c = 1; $c -le $chapters; $c++) {
        $sel.Style = $doc.Styles.Item(-2)   # Heading 1
        $sel.TypeText("Chapter $c - Results and measures"); $sel.TypeParagraph()
        for ($s = 1; $s -le 3; $s++) {
            $sel.Style = $doc.Styles.Item(-3)   # Heading 2
            $sel.TypeText("$c.$s Section"); $sel.TypeParagraph()
            $sel.Style = $doc.Styles.Item(-1)   # Normal
            $sel.TypeText((Get-Paragraph ($c * 10 + $s) 9)); $sel.TypeParagraph()
            $sel.Font.Italic = 1
            $sel.TypeText((Get-Paragraph ($c * 10 + $s + 3) 3)); $sel.TypeParagraph()
            $sel.Font.Italic = 0
            $sel.Font.Bold = 1; $sel.TypeText('Note: '); $sel.Font.Bold = 0
            $sel.TypeText((Get-Paragraph ($c + $s) 4)); $sel.TypeParagraph()
        }
        $table = $doc.Tables.Add($sel.Range, 6, 4)
        $table.Borders.Enable = 1
        for ($r = 1; $r -le 6; $r++) {
            for ($k = 1; $k -le 4; $k++) {
                $text = if ($r -eq 1) { @('Region', 'Orders', 'Revenue', 'Change')[$k - 1] }
                        elseif ($k -eq 1) { @('North', 'South', 'East', 'West', 'Total')[$r - 2] }
                        else { '{0:N2}' -f (($c * 131 + $r * 17 + $k * 29) % 1000 + 0.5) }
                $table.Cell($r, $k).Range.Text = $text
            }
        }
        $sel.EndKey(6) | Out-Null   # end of document
        $sel.TypeParagraph()
        if ($withPhotos -and $photos.Count) {
            $shape = $sel.InlineShapes.AddPicture($photos[($c - 1) % $photos.Count])
            $shape.LockAspectRatio = -1
            $shape.Width = 400
            $sel.TypeParagraph()
            $sel.TypeText("Figure $c - site photograph"); $sel.TypeParagraph()
        }
    }
}
Step 'Word' {
    $jobs = @('word_brief.pdf', 'word_bericht_getaggt.pdf', 'word_bericht_fotos.pdf', 'word_bericht_fotos_klein.pdf') | Where-Object { Need $_ }
    if (-not $jobs) { return }
    $word = New-Object -ComObject Word.Application
    try {
        $word.Visible = $false
        $word.DisplayAlerts = 0
        if ($out = Need 'word_brief.pdf') {
            $doc = $word.Documents.Add()
            $sel = $word.Selection
            $sel.TypeText('Example Ltd, 1 Market Street, Sampletown'); $sel.TypeParagraph(); $sel.TypeParagraph()
            $sel.Font.Bold = 1; $sel.TypeText('Your enquiry of last week'); $sel.Font.Bold = 0; $sel.TypeParagraph()
            $sel.TypeText('Dear Sir or Madam,'); $sel.TypeParagraph()
            1..3 | ForEach-Object { $sel.TypeText((Get-Paragraph $_ 5)); $sel.TypeParagraph() }
            $sel.TypeText('Yours faithfully'); $sel.TypeParagraph()
            Export-Word $doc $out 0 0 $false
            $doc.Close(0)
        }
        if ($out = Need 'word_bericht_getaggt.pdf') {
            $doc = $word.Documents.Add()
            Add-Report $word $doc 10 $false
            Export-Word $doc $out 0 1 $true
            $doc.Close(0)
        }
        $big = Need 'word_bericht_fotos.pdf'
        $small = Need 'word_bericht_fotos_klein.pdf'
        if ($big -or $small) {
            $doc = $word.Documents.Add()
            Add-Report $word $doc 6 $true
            if ($big) { Export-Word $doc $big 0 1 $true }
            if ($small) { Export-Word $doc $small 1 0 $false }
            $doc.Close(0)
        }
    } finally {
        $word.Quit()
        [void][Runtime.InteropServices.Marshal]::ReleaseComObject($word)
    }
}

# ----------------------------------------------------------------- Excel
Step 'Excel' {
    $table = Need 'excel_tabelle.pdf'
    $chart = Need 'excel_diagramm.pdf'
    if (-not ($table -or $chart)) { return }
    $excel = New-Object -ComObject Excel.Application
    try {
        $excel.Visible = $false
        $excel.DisplayAlerts = $false
        if ($table) {
            $wb = $excel.Workbooks.Add()
            $ws = $wb.Worksheets.Item(1)
            $rows = 1500
            $data = New-Object 'object[,]' ($rows + 1), 7
            $head = 'No', 'Article', 'Customer', 'Date', 'Quantity', 'Price', 'Sum'
            for ($k = 0; $k -lt 7; $k++) { $data[0, $k] = $head[$k] }
            for ($r = 1; $r -le $rows; $r++) {
                $data[$r, 0] = $r
                $data[$r, 1] = "Article $(($r * 37) % 211)"
                $data[$r, 2] = "Customer $(($r * 13) % 97)"
                $data[$r, 3] = "2026-{0:00}-{1:00}" -f (($r % 12) + 1), (($r % 28) + 1)
                $data[$r, 4] = ($r * 7) % 50 + 1
                $data[$r, 5] = (($r * 131) % 9000) / 100 + 1
                $data[$r, 6] = $data[$r, 4] * $data[$r, 5]
            }
            $range = $ws.Range($ws.Cells.Item(1, 1), $ws.Cells.Item($rows + 1, 7))
            $range.Value2 = $data
            $ws.Rows.Item(1).Font.Bold = $true
            $range.Borders.LineStyle = 1
            [void]$ws.Columns.AutoFit()
            $wb.ExportAsFixedFormat(0, $table)
            $wb.Close($false)
        }
        if ($chart) {
            $wb = $excel.Workbooks.Add()
            $ws = $wb.Worksheets.Item(1)
            $months = 'Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'
            $ws.Cells.Item(1, 1).Value2 = 'Month'; $ws.Cells.Item(1, 2).Value2 = 'Plan'; $ws.Cells.Item(1, 3).Value2 = 'Actual'
            for ($m = 0; $m -lt 12; $m++) {
                $ws.Cells.Item($m + 2, 1).Value2 = $months[$m]
                $ws.Cells.Item($m + 2, 2).Value2 = 100 + $m * 9
                $ws.Cells.Item($m + 2, 3).Value2 = 90 + (($m * 37) % 60)
            }
            foreach ($type in 51, 4, 5) {   # columns, line, pie
                $shape = $ws.Shapes.AddChart2(-1, $type)
                $shape.Chart.SetSourceData($ws.Range('A1:C13'))
                $shape.Left = 220
                $shape.Top = 10 + 260 * @(51, 4, 5).IndexOf($type)
            }
            $wb.ExportAsFixedFormat(0, $chart)
            $wb.Close($false)
        }
    } finally {
        $excel.Quit()
        [void][Runtime.InteropServices.Marshal]::ReleaseComObject($excel)
    }
}

# ------------------------------------------------------------ PowerPoint
Step 'PowerPoint' {
    $out = Need 'powerpoint_folien.pdf'
    if (-not $out) { return }
    $ppt = New-Object -ComObject PowerPoint.Application
    try {
        $pres = $ppt.Presentations.Add(0)   # no window
        for ($i = 1; $i -le 10; $i++) {
            $slide = $pres.Slides.Add($i, 2)   # title and text
            $slide.Shapes.Item(1).TextFrame.TextRange.Text = "Slide $i - status of the project"
            $slide.Shapes.Item(2).TextFrame.TextRange.Text = (0..3 | ForEach-Object { $sentences[($i + $_ * 3) % $sentences.Count] }) -join "`r"
            if ($photos.Count -and ($i % 2 -eq 0)) {
                $slide.Shapes.Item(2).Width = $slide.Shapes.Item(2).Width / 2
                [void]$slide.Shapes.AddPicture($photos[($i / 2) % $photos.Count], 0, -1, 500, 150, 400, 225)
            }
        }
        $pres.SaveAs($out, 32)   # PDF
        $pres.Close()
    } finally {
        $ppt.Quit()
        [void][Runtime.InteropServices.Marshal]::ReleaseComObject($ppt)
    }
}

# ------------------------------------------------------------------ Edge
Step 'Edge' {
    $out = Need 'edge_webseite.pdf'
    if (-not $out) { return }
    $edge = @("${env:ProgramFiles(x86)}\Microsoft\Edge\Application\msedge.exe", "$env:ProgramFiles\Microsoft\Edge\Application\msedge.exe") |
        Where-Object { Test-Path -LiteralPath $_ } | Select-Object -First 1
    if (-not $edge) { throw 'Microsoft Edge not found' }
    $html = Join-Path $work 'page.html'
    $body = New-Object Text.StringBuilder
    [void]$body.Append('<!doctype html><html><head><meta charset="utf-8"><title>Annual report</title><style>body{font-family:Segoe UI,Arial,sans-serif;margin:2em;line-height:1.5}h1{color:#1a4d8f}h2{border-bottom:1px solid #999}table{border-collapse:collapse;width:100%}td,th{border:1px solid #888;padding:4px 8px}th{background:#e8eef7}img{max-width:100%}code{font-family:Consolas,monospace;background:#f2f2f2}.box{background:linear-gradient(90deg,#e8eef7,#fff);padding:1em;border-radius:8px}</style></head><body><h1>Annual report</h1>')
    for ($c = 1; $c -le 8; $c++) {
        [void]$body.Append("<h2>$c. Topic</h2><p>$(Get-Paragraph $c 8)</p><div class='box'><em>$(Get-Paragraph ($c + 4) 3)</em> <code>order-$c</code></div>")
        [void]$body.Append('<table><tr><th>Region</th><th>Orders</th><th>Revenue</th></tr>')
        foreach ($r in 'North', 'South', 'East', 'West') { [void]$body.Append("<tr><td>$r</td><td>$(($c * 131 + $r.Length * 17) % 1000)</td><td>$(($c * 577 + $r[0]) % 10000)</td></tr>") }
        [void]$body.Append('</table>')
        if ($photos.Count -and ($c % 3 -eq 1)) { [void]$body.Append("<p><img src='file:///$($photos[$c % $photos.Count] -replace '\\', '/')'></p>") }
    }
    [void]$body.Append('</body></html>')
    [IO.File]::WriteAllText($html, $body.ToString(), (New-Object Text.UTF8Encoding $false))
    $profile = Join-Path $work 'edge-profile'
    $arguments = @('--headless', '--disable-gpu', '--no-first-run', "--user-data-dir=`"$profile`"", '--no-pdf-header-footer', "--print-to-pdf=`"$out`"", "`"file:///$($html -replace '\\', '/')`"")
    $p = Start-Process -FilePath $edge -ArgumentList $arguments -PassThru -WindowStyle Hidden
    if (-not $p.WaitForExit(120000)) { $p.Kill(); throw 'Edge timed out' }
    if (-not (Test-Path -LiteralPath $out)) { throw 'Edge wrote no PDF' }
}

# --------------------------------------------------------------- Scanner
# A PDF whose pages are one JPEG each, as scanners and phone apps write it.
function Write-JpegPdf([string] $out, [object[]] $pages) {
    # $pages: @{ Jpeg = bytes; W = px; H = px; PageW = pt; PageH = pt }
    $ms = New-Object IO.MemoryStream
    $offsets = New-Object Collections.Generic.List[long]
    $ascii = [Text.Encoding]::ASCII
    $put = { param($s) $b = $ascii.GetBytes($s); $ms.Write($b, 0, $b.Length) }
    & $put "%PDF-1.4`n"
    $n = $pages.Count
    # Objects: 1 catalog, 2 pages, then per page: page, content, image.
    $kids = (0..($n - 1) | ForEach-Object { "$(3 + $_ * 3) 0 R" }) -join ' '
    $offsets.Add($ms.Position); & $put "1 0 obj`n<< /Type /Catalog /Pages 2 0 R >>`nendobj`n"
    $offsets.Add($ms.Position); & $put "2 0 obj`n<< /Type /Pages /Count $n /Kids [$kids] >>`nendobj`n"
    for ($i = 0; $i -lt $n; $i++) {
        $pg = $pages[$i]
        $id = 3 + $i * 3
        $content = "q $($pg.PageW) 0 0 $($pg.PageH) 0 0 cm /Im0 Do Q"
        $offsets.Add($ms.Position)
        & $put "$id 0 obj`n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 $($pg.PageW) $($pg.PageH)] /Contents $($id + 1) 0 R /Resources << /XObject << /Im0 $($id + 2) 0 R >> >> >>`nendobj`n"
        $offsets.Add($ms.Position)
        & $put "$($id + 1) 0 obj`n<< /Length $($content.Length) >>`nstream`n$content`nendstream`nendobj`n"
        $offsets.Add($ms.Position)
        & $put "$($id + 2) 0 obj`n<< /Type /XObject /Subtype /Image /Width $($pg.W) /Height $($pg.H) /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /DCTDecode /Length $($pg.Jpeg.Length) >>`nstream`n"
        $ms.Write($pg.Jpeg, 0, $pg.Jpeg.Length)
        & $put "`nendstream`nendobj`n"
    }
    $xref = $ms.Position
    & $put "xref`n0 $($offsets.Count + 1)`n0000000000 65535 f `n"
    foreach ($o in $offsets) { & $put ('{0:0000000000} 00000 n `n' -f $o) }
    & $put "trailer`n<< /Size $($offsets.Count + 1) /Root 1 0 R >>`nstartxref`n$xref`n%%EOF`n"
    [IO.File]::WriteAllBytes($out, $ms.ToArray())
}
function Get-JpegBytes([Drawing.Bitmap] $bmp, [int] $quality) {
    $codec = [Drawing.Imaging.ImageCodecInfo]::GetImageEncoders() | Where-Object { $_.MimeType -eq 'image/jpeg' }
    $params = New-Object Drawing.Imaging.EncoderParameters 1
    $params.Param[0] = New-Object Drawing.Imaging.EncoderParameter ([Drawing.Imaging.Encoder]::Quality), ([long]$quality)
    $ms = New-Object IO.MemoryStream
    $bmp.Save($ms, $codec, $params)
    , $ms.ToArray()
}
Step 'Scanner' {
    Add-Type -AssemblyName System.Drawing
    if ($out = Need 'scan_text_jpeg.pdf') {
        # A4 at 200 dpi, slightly grey paper, text a little rotated: a scan.
        $pages = foreach ($n in 1..4) {
            $bmp = New-Object Drawing.Bitmap 1654, 2339
            $g = [Drawing.Graphics]::FromImage($bmp)
            $g.Clear([Drawing.Color]::FromArgb(246, 244, 238))
            $g.TextRenderingHint = 'AntiAlias'
            $g.RotateTransform(0.4 * (($n % 3) - 1))
            $font = New-Object Drawing.Font 'Times New Roman', 30, ([Drawing.GraphicsUnit]::Pixel)
            $bold = New-Object Drawing.Font 'Arial', 44, ([Drawing.FontStyle]::Bold), ([Drawing.GraphicsUnit]::Pixel)
            $g.DrawString("Minutes of the meeting, page $n", $bold, [Drawing.Brushes]::Black, 150, 150)
            $y = 280
            for ($p = 0; $p -lt 9; $p++) {
                $rect = New-Object Drawing.RectangleF 150, $y, 1350, 200
                $g.DrawString((Get-Paragraph ($n * 11 + $p) 5), $font, [Drawing.Brushes]::Black, $rect)
                $y += 215
            }
            $g.Dispose()
            @{ Jpeg = (Get-JpegBytes $bmp 75); W = 1654; H = 2339; PageW = 595; PageH = 842 }
            $bmp.Dispose()
        }
        Write-JpegPdf $out @($pages)
    }
    if (($out = Need 'fotos_jpeg.pdf') -and $photos.Count) {
        $pages = foreach ($f in $photos | Select-Object -First 4) {
            $img = [Drawing.Image]::FromFile($f)
            $w = $img.Width; $h = $img.Height
            $img.Dispose()
            @{ Jpeg = [IO.File]::ReadAllBytes($f); W = $w; H = $h; PageW = 842; PageH = [int](842 * $h / $w) }
        }
        Write-JpegPdf $out @($pages)
    }
}

# ----------------------------------------------------------- Ghostscript
Step 'Ghostscript documents' {
    $gs = Get-ChildItem (Join-Path $env:ProgramFiles 'gs\*') -Directory -ErrorAction SilentlyContinue | Select-Object -Last 1
    if (-not $gs) { throw 'Ghostscript not installed' }
    $pick = @{
        'doc\Ghostscript.pdf'                         = 'handbuch_sphinx_latex.pdf'
        'doc\GS9_Color_Management.pdf'                = 'handbuch_latex_grafiken.pdf'
        'doc\pclxps\ghostpdl.pdf'                     = 'handbuch_kurz.pdf'
        'doc\colormanage\figures\Object_Color.pdf'    = 'grafik_illustrator_gross.pdf'
        'doc\colormanage\figures\architecture.pdf'    = 'grafik_illustrator_klein.pdf'
        'examples\annots.pdf'                         = 'formular_anmerkungen.pdf'
        'examples\text_graphic_image.pdf'             = 'text_grafik_bild.pdf'
        'examples\text_graph_image_cmyk_rgb.pdf'      = 'text_grafik_bild_cmyk.pdf'
    }
    foreach ($k in $pick.Keys) {
        $src = Join-Path $gs.FullName $k
        if ((Test-Path -LiteralPath $src) -and ($dst = Need $pick[$k])) { Copy-Item -LiteralPath $src -Destination $dst }
    }
}

Remove-Item -LiteralPath $work -Recurse -Force -ErrorAction SilentlyContinue
$files = @(Get-ChildItem -LiteralPath $OutDir -Filter *.pdf | Sort-Object Name)
foreach ($f in $files) { '{0,10:N1} KiB  {1}' -f ($f.Length / 1kb), $f.Name }
Write-Host "$($files.Count) PDFs in $OutDir"
if (-not $files.Count) { throw 'no PDF could be produced' }
