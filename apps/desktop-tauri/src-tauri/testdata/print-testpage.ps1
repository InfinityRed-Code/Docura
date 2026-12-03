<#
  Prints a test document to a printer the way ordinary Windows programs do
  (GDI+, System.Drawing). Used by the end-to-end test of the virtual printer
  (src/vprinter.rs, e2e_print_to_a_test_queue) and by the printer benchmark
  (scripts/printer-bench.ps1).

  Pages: A4 portrait, A3 landscape, A0 portrait (as far as the driver offers
  the sizes), each with text in several fonts (umlauts, euro sign, quotes),
  4 pt text, lines, a curve, a gradient and a transparent shape.
  -Pages N prints N pages of A4 only.

  The default printer of Windows is the same after the script as before.

  Keep this file ASCII-only: Windows PowerShell 5.1 reads BOM-less scripts in
  the ANSI code page.
#>
param(
    [Parameter(Mandatory = $true)] [string] $Printer,
    [string] $JobName = 'Docura Testdruck',
    [int] $Pages = 0
)

$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing

# With "Let Windows manage my default printer" Windows makes the printer of
# the last print job the default printer, here a test queue. Remember the
# default before printing and put it back right after.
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

$doc = New-Object System.Drawing.Printing.PrintDocument
$doc.PrinterSettings.PrinterName = $Printer
if (-not $doc.PrinterSettings.IsValid) { throw "printer '$Printer' not found" }
$doc.DocumentName = $JobName
$doc.PrintController = New-Object System.Drawing.Printing.StandardPrintController

# Paper names differ by driver: "A0" or "ISOA0".
$plan = @(@(@('A4'), $false), @(@('A3'), $true), @(@('A0', 'ISOA0'), $false))
if ($Pages -gt 0) { $plan = @(1..$Pages | ForEach-Object { , @(@('A4'), $false) }) }
$script:page = 0

function Find-Size([string[]] $Names) {
    foreach ($s in $doc.PrinterSettings.PaperSizes) {
        if ($Names -contains $s.PaperName -or $Names -contains $s.Kind.ToString()) { return $s }
    }
    return $null
}

$doc.add_QueryPageSettings({
    param($s, $e)
    $p = $plan[$script:page]
    $size = Find-Size $p[0]
    if ($size) { $e.PageSettings.PaperSize = $size }
    $e.PageSettings.Landscape = $p[1]
})

# "Groesse", "Uebermut", "Strasse" with umlauts and sharp s, euro, per mille,
# German quotes, arrow.
$special = 'Gr' + [char]0xF6 + [char]0xDF + 'e ' + [char]0xDC + 'bermut Stra' + [char]0xDF + 'e ' +
    [char]0x20AC + ' ' + [char]0x2030 + ' ' + [char]0x201E + 'Zitat' + [char]0x201C + ' ' + [char]0x2192

$doc.add_PrintPage({
    param($s, $e)
    $g = $e.Graphics
    $y = 60
    foreach ($f in 'Arial', 'Times New Roman', 'Segoe UI', 'Consolas', 'Calibri') {
        $font = New-Object System.Drawing.Font($f, 14)
        $g.DrawString("Docura Seite $($script:page + 1) $f $special 0123456789", $font, [System.Drawing.Brushes]::Black, 60, $y)
        $y += 34
    }
    $small = New-Object System.Drawing.Font('Arial', 4)
    $g.DrawString('Vier Punkt: The quick brown fox jumps over the lazy dog', $small, [System.Drawing.Brushes]::Black, 60, $y)
    $y += 30
    $pen = New-Object System.Drawing.Pen([System.Drawing.Color]::Red, 2)
    $g.DrawLine($pen, 60, $y, 600, $y + 40)
    $g.DrawBezier($pen, 60, $y + 60, 200, $y - 20, 400, $y + 140, 600, $y + 60)
    $y += 160
    $rect = New-Object System.Drawing.Rectangle(60, $y, 300, 80)
    $brush = New-Object System.Drawing.Drawing2D.LinearGradientBrush($rect, [System.Drawing.Color]::Yellow, [System.Drawing.Color]::Blue, 0.0)
    $g.FillRectangle($brush, $rect)
    $glass = New-Object System.Drawing.SolidBrush([System.Drawing.Color]::FromArgb(120, 0, 160, 0))
    $g.FillEllipse($glass, 250, $y - 20, 200, 120)
    $script:page++
    $e.HasMorePages = $script:page -lt $plan.Count
})

$default = Get-DefaultPrinterName
try { $doc.Print() } finally { Restore-DefaultPrinter $default }
