<#
  Prints one job per paper size to a printer the way ordinary Windows
  programs do (GDI+, System.Drawing) and collects each job from the
  printer's file port. Used by scripts/printer-driver-admin-test.ps1 to
  check the driver package "Docura PDF Driver" (issue #31): do A0 ... A3,
  architectural/ANSI sizes and free sizes arrive at exactly that size,
  without margins and with searchable text?

  Each page carries: a frame on the page edge (shows clipping), the label
  of the size and its expected size in mm in the four corners and in the
  middle, and a line of text in Arial.

  Writes <OutDir>\<label>.ps per job and <OutDir>\print-sizes.json with
  what the driver offered and chose (paper name, kind, size in 1/100 inch,
  page bounds, printable area, colour).

  The default printer of Windows is the same after the script as before.

  Keep this file ASCII-only: Windows PowerShell 5.1 reads BOM-less scripts in
  the ANSI code page.
#>
param(
    [Parameter(Mandatory = $true)] [string] $Printer,
    [Parameter(Mandatory = $true)] [string] $PortFile,
    [Parameter(Mandatory = $true)] [string] $OutDir
)

$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing

Add-Type -Namespace DocuraSizes -Name Spooler -MemberDefinition @'
[DllImport("winspool.drv", CharSet = CharSet.Unicode, SetLastError = true)]
public static extern bool GetDefaultPrinter(System.Text.StringBuilder name, ref int size);
[DllImport("winspool.drv", CharSet = CharSet.Unicode, SetLastError = true)]
public static extern bool SetDefaultPrinter(string name);
'@

function Get-DefaultPrinterName {
    $size = 512
    $name = New-Object System.Text.StringBuilder $size
    if ([DocuraSizes.Spooler]::GetDefaultPrinter($name, [ref] $size)) { return $name.ToString() }
    return ''
}

# Label, paper names to look for (exact, or followed by a blank as in
# "A0 841 x 1189 mm"), width x height in mm, landscape, and how a free size
# is asked for: Mode PsCustom = the driver's "PostScript custom page size"
# form (DMPAPER 32767) with width and height, the way Word and others do
# it; User = a size of our own (DMPAPER_USER), what .NET makes of
# new PaperSize(); Xps = a WPF document with a PrintTicket of that size
# (XPS print path).
$Plan = @(
    @{ Label = 'A0';          Names = @('A0', 'ISOA0');            W = 841;  H = 1189; Landscape = $false },
    @{ Label = 'A3';          Names = @('A3', 'ISOA3');            W = 297;  H = 420;  Landscape = $false },
    @{ Label = 'Custom-500x300'; Names = @(); Mode = 'PsCustom';   W = 500;  H = 300;  Landscape = $false },
    @{ Label = 'Custom-500x300-user'; Names = @(); Mode = 'User';  W = 500;  H = 300;  Landscape = $false },
    @{ Label = 'A2';          Names = @('A2', 'ISOA2');            W = 420;  H = 594;  Landscape = $false },
    @{ Label = 'A1';          Names = @('A1', 'ISOA1');            W = 594;  H = 841;  Landscape = $false },
    @{ Label = 'A3-landscape'; Names = @('A3', 'ISOA3');           W = 297;  H = 420;  Landscape = $true },
    @{ Label = 'ArchD';       Names = @('Arch D', 'ARCHD');        W = 609.6; H = 914.4; Landscape = $false },
    @{ Label = 'ANSI-E';      Names = @('ANSI E', 'AnsiE');        W = 863.6; H = 1117.6; Landscape = $false },
    @{ Label = 'Custom-1000x700'; Names = @(); Mode = 'PsCustom';  W = 1000; H = 700;  Landscape = $false },
    @{ Label = 'A4';          Names = @('A4', 'ISOA4');            W = 210;  H = 297;  Landscape = $false },
    @{ Label = 'Xps-A0';      Names = @(); Mode = 'Xps';           W = 841;  H = 1189; Landscape = $false },
    @{ Label = 'Xps-Custom-500x300'; Names = @(); Mode = 'Xps';    W = 500;  H = 300;  Landscape = $false },
    @{ Label = 'Xps-Custom-1000x700'; Names = @(); Mode = 'Xps';   W = 1000; H = 700;  Landscape = $false },
    # PrintTickets the way a dialog of the driver writes them: a named size
    # of the driver, or "PostScript custom page size" with its parameters.
    @{ Label = 'XpsNamed-A0'; Names = @(); Mode = 'Xps'; Option = 'ns0000:A0'; W = 841; H = 1189; Landscape = $false },
    @{ Label = 'XpsPsCustom-500x300'; Names = @(); Mode = 'Xps'; Option = 'psk:PSCustomMediaSize'; W = 500; H = 300; Landscape = $false },
    @{ Label = 'XpsPsCustom-1000x700'; Names = @(); Mode = 'Xps'; Option = 'psk:PSCustomMediaSize'; W = 1000; H = 700; Landscape = $false },
    @{ Label = 'XpsPsCustom-300x500'; Names = @(); Mode = 'Xps'; Option = 'psk:PSCustomMediaSize'; W = 300; H = 500; Landscape = $false },
    @{ Label = 'XpsPsCustom-500x300-o1'; Names = @(); Mode = 'Xps'; Option = 'psk:PSCustomMediaSize'; Orient = 1; W = 500; H = 300; Landscape = $false },
    @{ Label = 'XpsPsCustom-500x300-o2'; Names = @(); Mode = 'Xps'; Option = 'psk:PSCustomMediaSize'; Orient = 2; W = 500; H = 300; Landscape = $false },
    @{ Label = 'XpsPsCustom-500x300-o3'; Names = @(); Mode = 'Xps'; Option = 'psk:PSCustomMediaSize'; Orient = 3; W = 500; H = 300; Landscape = $false },
    # GDI with the DEVMODE the driver makes of such a ticket (what a program
    # gets after the user picked the size in the driver's dialog).
    @{ Label = 'GdiTicket-500x300'; Names = @(); Mode = 'GdiTicket'; W = 500; H = 300; Landscape = $false },
    @{ Label = 'GdiTicket-1000x700'; Names = @(); Mode = 'GdiTicket'; W = 1000; H = 700; Landscape = $false }
)

# PrintTicket XML that selects $Option for PageMediaSize; for
# psk:PSCustomMediaSize with width and height in microns.
function New-SizeTicket($p) {
    $ns = 'xmlns:psf="http://schemas.microsoft.com/windows/2003/08/printing/printschemaframework" xmlns:psk="http://schemas.microsoft.com/windows/2003/08/printing/printschemakeywords" xmlns:ns0000="http://schemas.microsoft.com/windows/2006/06/printing/printschemakeywords/MSxpsPS" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xmlns:xsd="http://www.w3.org/2001/XMLSchema"'
    if ($p.Option -eq 'psk:PSCustomMediaSize') {
        $props = ''; $inits = ''
        $vals = [ordered]@{ PSWidth = [int]($p.W * 1000); PSHeight = [int]($p.H * 1000); PSWidthOffset = 0; PSHeightOffset = 0; PSOrientation = [int]$p.Orient }
        foreach ($k in $vals.Keys) {
            $props += "<psf:ScoredProperty name=`"psk:$k`"><psf:ParameterRef name=`"psk:PageMediaSize$k`"/></psf:ScoredProperty>"
            $inits += "<psf:ParameterInit name=`"psk:PageMediaSize$k`"><psf:Value xsi:type=`"xsd:integer`">$($vals[$k])</psf:Value></psf:ParameterInit>"
        }
        $xml = "<psf:PrintTicket $ns version=`"1`"><psf:Feature name=`"psk:PageMediaSize`"><psf:Option name=`"psk:PSCustomMediaSize`">$props</psf:Option></psf:Feature>$inits</psf:PrintTicket>"
    } else {
        $xml = "<psf:PrintTicket $ns version=`"1`"><psf:Feature name=`"psk:PageMediaSize`"><psf:Option name=`"$($p.Option)`"/></psf:Feature></psf:PrintTicket>"
    }
    $ms = New-Object IO.MemoryStream (,[Text.Encoding]::UTF8.GetBytes($xml))
    return New-Object System.Printing.PrintTicket $ms
}

# DEVMODE for a ticket, through the driver (PrintTicketConverter).
function Get-TicketDevmode($p) {
    Add-Type -AssemblyName ReachFramework, System.Printing
    $conv = New-Object System.Printing.Interop.PrintTicketConverter($Printer, 1)
    try {
        $merged = $null
        $server = New-Object System.Printing.LocalPrintServer
        try {
            $pq = $server.GetPrintQueue($Printer)
            try { $merged = $pq.MergeAndValidatePrintTicket($pq.DefaultPrintTicket, (New-SizeTicket @{ Option = 'psk:PSCustomMediaSize'; W = $p.W; H = $p.H })).ValidatedPrintTicket }
            finally { $pq.Dispose() }
        } finally { $server.Dispose() }
        return , $conv.ConvertPrintTicketToDevMode($merged, [System.Printing.Interop.BaseDevModeType]::PrinterDefault)
    } finally { $conv.Dispose() }
}

New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$report = @()
$default = Get-DefaultPrinterName

function Wait-JobDone {
    $start = Get-Date
    while ((Get-Date) - $start -lt [TimeSpan]::FromMinutes(3)) {
        $jobs = @(Get-PrintJob -PrinterName $Printer -ErrorAction SilentlyContinue)
        if ($jobs.Count -eq 0 -and (Test-Path -LiteralPath $PortFile)) {
            $a = (Get-Item -LiteralPath $PortFile).Length
            Start-Sleep -Milliseconds 700
            if ($a -gt 0 -and (Get-Item -LiteralPath $PortFile).Length -eq $a) { return $true }
        }
        Start-Sleep -Milliseconds 300
    }
    return $false
}

# A WPF document of one page, printed with a PrintTicket of exactly that
# size (an unnamed PageMediaSize: the driver takes it as a free size or
# snaps it to one of its sizes). Handles are disposed, otherwise the
# spooler cannot delete the queue afterwards.
function Invoke-XpsJob($p) {
    Add-Type -AssemblyName PresentationCore, PresentationFramework, ReachFramework, System.Printing
    $w = $p.W / 25.4 * 96; $h = $p.H / 25.4 * 96
    $seen = $null
    $server = New-Object System.Printing.LocalPrintServer
    try {
        $pq = $server.GetPrintQueue($Printer)
        try {
            $page = New-Object System.Windows.Documents.FixedPage
            $page.Width = $w; $page.Height = $h
            $rect = New-Object System.Windows.Shapes.Rectangle
            $rect.Width = $w - 2; $rect.Height = $h - 2
            $rect.Stroke = [System.Windows.Media.Brushes]::Red; $rect.StrokeThickness = 2
            [System.Windows.Documents.FixedPage]::SetLeft($rect, 1); [System.Windows.Documents.FixedPage]::SetTop($rect, 1)
            [void]$page.Children.Add($rect)
            $tb = New-Object System.Windows.Controls.TextBlock
            $tb.Text = "Docura $($p.Label) $($p.W) x $($p.H) mm"
            $tb.FontFamily = New-Object System.Windows.Media.FontFamily('Arial'); $tb.FontSize = 16
            [System.Windows.Documents.FixedPage]::SetLeft($tb, 6); [System.Windows.Documents.FixedPage]::SetTop($tb, 6)
            [void]$page.Children.Add($tb)
            $pc = New-Object System.Windows.Documents.PageContent
            ([System.Windows.Markup.IAddChild]$pc).AddChild($page)
            $doc = New-Object System.Windows.Documents.FixedDocument
            $doc.DocumentPaginator.PageSize = New-Object System.Windows.Size($w, $h)
            [void]$doc.Pages.Add($pc)
            if ($p.Option) {
                $ticket = New-SizeTicket $p
            } else {
                $ticket = $pq.DefaultPrintTicket.Clone()
                $ticket.PageMediaSize = New-Object System.Printing.PageMediaSize($w, $h)
                $ticket.PageOrientation = [System.Printing.PageOrientation]::Portrait
            }
            $valid = $pq.MergeAndValidatePrintTicket($pq.DefaultPrintTicket, $ticket).ValidatedPrintTicket
            $vs = $valid.PageMediaSize
            $seen = [ordered]@{ Validated = "$($vs.PageMediaSizeName) $([math]::Round($vs.Width / 96 * 25.4, 1)) x $([math]::Round($vs.Height / 96 * 25.4, 1)) mm" }
            $pq.CurrentJobSettings.Description = "Docura Format $($p.Label)"
            $writer = [System.Printing.PrintQueue]::CreateXpsDocumentWriter($pq)
            $writer.Write($doc, $valid)
        } finally { $pq.Dispose() }
    } finally { $server.Dispose() }
    $ok = Wait-JobDone
    $file = Join-Path $OutDir "$($p.Label).ps"
    if ($ok) { Move-Item -LiteralPath $PortFile -Destination $file -Force }
    Write-Host "print-sizes: $($p.Label) -> $(if ($ok) { $file } else { 'NO JOB ARRIVED' }) (ticket: $($seen.Validated))"
    return [ordered]@{ Label = $p.Label; Expected = "$($p.W) x $($p.H) mm"; Arrived = $ok; Paper = 'XPS PrintTicket'; Seen = $seen }
}

try {
    $probe = New-Object System.Drawing.Printing.PrinterSettings
    $probe.PrinterName = $Printer
    if (-not $probe.IsValid) { throw "printer '$Printer' not found" }
    $offered = @($probe.PaperSizes | ForEach-Object { [ordered]@{ Name = $_.PaperName; Kind = $_.Kind.ToString(); RawKind = $_.RawKind; W = $_.Width; H = $_.Height } })

    foreach ($p in $Plan) {
        Remove-Item -LiteralPath $PortFile -Force -ErrorAction SilentlyContinue
        try {
            if ($p.Mode -eq 'Xps') { $report += Invoke-XpsJob $p; continue }
            $doc = New-Object System.Drawing.Printing.PrintDocument
            $doc.PrinterSettings.PrinterName = $Printer
            $doc.DocumentName = "Docura Format $($p.Label)"
            $doc.PrintController = New-Object System.Drawing.Printing.StandardPrintController
            $size = $null
            foreach ($s in $doc.PrinterSettings.PaperSizes) {
                foreach ($n in $p.Names) {
                    if ($s.PaperName -eq $n -or $s.PaperName -like "$n *" -or $s.Kind.ToString() -eq $n) { $size = $s; break }
                }
                if ($size) { break }
            }
            $hundredths = @([int][math]::Round($p.W / 25.4 * 100), [int][math]::Round($p.H / 25.4 * 100))
            if (-not $size -and $p.Mode -eq 'PsCustom') {
                # .NET does not let the driver's form change its size; a form
                # of our own with that number does the same (dmPaperSize 32767
                # with dmPaperWidth/Length).
                $ps = $doc.PrinterSettings.PaperSizes | Where-Object RawKind -eq 32767 | Select-Object -First 1
                if ($ps) {
                    $size = New-Object System.Drawing.Printing.PaperSize($ps.PaperName, $hundredths[0], $hundredths[1])
                    $size.RawKind = 32767
                }
            }
            if ($p.Mode -eq 'GdiTicket') {
                $dm = Get-TicketDevmode $p
                $hdm = [Runtime.InteropServices.Marshal]::AllocHGlobal($dm.Length)
                try {
                    [Runtime.InteropServices.Marshal]::Copy($dm, 0, $hdm, $dm.Length)
                    $doc.PrinterSettings.SetHdevmode($hdm)
                    $doc.DefaultPageSettings.SetHdevmode($hdm)
                } finally { [Runtime.InteropServices.Marshal]::FreeHGlobal($hdm) }
                $size = $doc.DefaultPageSettings.PaperSize
            }
            if (-not $size) {
                # DMPAPER_USER with dmPaperWidth/Length.
                $size = New-Object System.Drawing.Printing.PaperSize("Docura $($p.Label)", $hundredths[0], $hundredths[1])
            }
            if ($p.Mode -ne 'GdiTicket') { $doc.DefaultPageSettings.PaperSize = $size }
            $doc.DefaultPageSettings.Landscape = $p.Landscape
            $doc.DefaultPageSettings.Margins = New-Object System.Drawing.Printing.Margins(0, 0, 0, 0)
            $script:seen = $null
            $label = $p.Label
            $expect = if ($p.Landscape) { "$($p.H) x $($p.W) mm" } else { "$($p.W) x $($p.H) mm" }
            $doc.add_PrintPage({
                param($s, $e)
                $g = $e.Graphics
                $b = $e.PageBounds
                $script:seen = [ordered]@{
                    PageBounds = "$($b.Width) x $($b.Height)"
                    Printable = "$($e.PageSettings.PrintableArea.X),$($e.PageSettings.PrintableArea.Y) $($e.PageSettings.PrintableArea.Width) x $($e.PageSettings.PrintableArea.Height)"
                    HardMargin = "$($e.PageSettings.HardMarginX),$($e.PageSettings.HardMarginY)"
                    Color = $e.PageSettings.Color
                }
                # Draw in page coordinates: undo the hard margin offset.
                $g.TranslateTransform(-$e.PageSettings.HardMarginX, -$e.PageSettings.HardMarginY)
                $pen = New-Object System.Drawing.Pen([System.Drawing.Color]::Red, 2)
                $g.DrawRectangle($pen, 1, 1, $b.Width - 2, $b.Height - 2)
                $font = New-Object System.Drawing.Font('Arial', 12)
                $text = "Docura $label $expect"
                $sz = $g.MeasureString($text, $font)
                $g.DrawString($text, $font, [System.Drawing.Brushes]::Black, 4, 4)
                $g.DrawString($text, $font, [System.Drawing.Brushes]::Black, $b.Width - $sz.Width - 4, 4)
                $g.DrawString($text, $font, [System.Drawing.Brushes]::Black, 4, $b.Height - $sz.Height - 4)
                $g.DrawString($text, $font, [System.Drawing.Brushes]::Black, $b.Width - $sz.Width - 4, $b.Height - $sz.Height - 4)
                $big = New-Object System.Drawing.Font('Arial', 28)
                $g.DrawString("Mitte $label", $big, [System.Drawing.Brushes]::Blue, $b.Width / 2 - 100, $b.Height / 2)
                $e.HasMorePages = $false
            })
            $doc.Print()
            $ok = Wait-JobDone
            $file = Join-Path $OutDir "$label.ps"
            if ($ok) { Move-Item -LiteralPath $PortFile -Destination $file -Force }
            $report += [ordered]@{
                Label = $label; Expected = $expect; Arrived = $ok
                Paper = [ordered]@{ Name = $size.PaperName; Kind = $size.Kind.ToString(); W = $size.Width; H = $size.Height }
                Seen = $script:seen
            }
            Write-Host "print-sizes: $label -> $(if ($ok) { $file } else { 'NO JOB ARRIVED' })"
        } catch {
            Write-Host "print-sizes: $($p.Label) FAILED: $($_.Exception.Message)"
            $report += [ordered]@{ Label = $p.Label; Arrived = $false; Error = $_.Exception.Message }
        }
    }
} finally {
    if ($default -and (Get-DefaultPrinterName) -ne $default) { [void][DocuraSizes.Spooler]::SetDefaultPrinter($default) }
    [ordered]@{ Printer = $Printer; Offered = $offered; Jobs = $report } | ConvertTo-Json -Depth 6 |
        Set-Content -LiteralPath (Join-Path $OutDir 'print-sizes.json') -Encoding UTF8
}
