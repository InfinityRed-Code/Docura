<#
  Writes the GPD of the XPS printer driver (issue #50): every paper size of
  the PostScript driver of #31 (ISO A0-A6, ISO B1-B5, JIS B4/B5, Letter,
  Legal, Executive, Statement, Tabloid/Ledger, ANSI C-E, Arch A-E1) plus
  free sizes (CUSTOMSIZE) up to 3276 mm, no unprintable margin, colour.

  Names: sizes Windows knows (a DMPAPER number) use the standard option
  keyword and the system name (*rcNameID: =RCID_DMPAPER_SYSTEM_NAME); the
  others a plain *Name. *CodePage: 1252 is required: without it the v4
  configuration module reads the bytes of *Name as UTF-16 and registers
  forms with garbled names (scripts/printer-forms.ps1 removes those).

    powershell -ExecutionPolicy Bypass -File scripts\gen-printer-gpd.ps1 -Out <file.gpd> [-Model <name>]

  Keep this file ASCII-only.
#>
param(
    [Parameter(Mandatory = $true)] [string] $Out,
    [string] $Model = 'Docura PDF Driver'
)
$ErrorActionPreference = 'Stop'

# keyword, name (custom sizes only), width x height in points
$Sizes = @(
    @('DocuraA0', 'A0 841 x 1189 mm', 2384, 3370),
    @('DocuraA1', 'A1 594 x 841 mm', 1684, 2384),
    @('A2', $null, 1191, 1684),
    @('A3', $null, 842, 1191),
    @('A4', $null, 595, 842),
    @('A5', $null, 420, 595),
    @('A6', $null, 297, 420),
    @('DocuraISOB1', 'B1 (ISO) 707 x 1000 mm', 2004, 2835),
    @('DocuraISOB2', 'B2 (ISO) 500 x 707 mm', 1417, 2004),
    @('DocuraISOB3', 'B3 (ISO) 353 x 500 mm', 1001, 1417),
    @('DocuraISOB4', 'B4 (ISO) 250 x 353 mm', 709, 1001),
    @('DocuraISOB5', 'B5 (ISO) 176 x 250 mm', 499, 709),
    @('B4', $null, 729, 1032),
    @('B5', $null, 516, 729),
    @('LETTER', $null, 612, 792),
    @('LEGAL', $null, 612, 1008),
    @('EXECUTIVE', $null, 522, 756),
    @('STATEMENT', $null, 396, 612),
    @('TABLOID', $null, 792, 1224),
    @('LEDGER', $null, 1224, 792),
    @('CSHEET', $null, 1224, 1584),
    @('DSHEET', $null, 1584, 2448),
    @('ESHEET', $null, 2448, 3168),
    @('DocuraARCHA', 'Arch A 9 x 12 in', 648, 864),
    @('DocuraARCHB', 'Arch B 12 x 18 in', 864, 1296),
    @('DocuraARCHC', 'Arch C 18 x 24 in', 1296, 1728),
    @('DocuraARCHD', 'Arch D 24 x 36 in', 1728, 2592),
    @('DocuraARCHE1', 'Arch E1 30 x 42 in', 2160, 3024),
    @('DocuraARCHE', 'Arch E 36 x 48 in', 2592, 3456)
)

# Master units: 1200 per inch.
function Units([double] $pt) { [int][math]::Round($pt * 1200 / 72) }

# A GPD string with the UTF-16LE bytes of $s, NUL-terminated.
function Wide([string] $s) {
    $hex = ($s.ToCharArray() | ForEach-Object { '{0:X2}{1:X2}' -f ([int]$_ -band 0xFF), ([int]$_ -shr 8) }) -join ''
    return '"<' + $hex + '0000>"'
}

$l = New-Object System.Collections.Generic.List[string]
function W([string] $s) { $l.Add($s) }

W '*% Docura PDF virtual printer: data file of the v4 driver (issue #50).'
W '*% Written by scripts/gen-printer-gpd.ps1; do not edit by hand.'
W '*% XPS output (empty filter pipeline): Docura converts the job itself.'
W '*GPDFileVersion: "1.0"'
W '*GPDSpecVersion: "1.0"'
W ('*GPDFileName:    "' + [IO.Path]::GetFileName($Out) + '"')
W '*Include:        "StdNames.gpd"'
W '*CodePage:       1252'
W ('*ModelName:      "' + $Model + '"')
W '*MasterUnits:    PAIR(1200, 1200)'
W '*ResourceDLL:    "unires.dll"'
W '*PrinterType:    PAGE'
W '*MaxCopies:      1'
W '*IsXPSDriver?:   TRUE'
W ''
W '*Feature: Orientation'
W '{'
W '    *rcNameID: =ORIENTATION_DISPLAY'
W '    *DefaultOption: PORTRAIT'
W '    *Option: PORTRAIT'
W '    {'
W '        *rcNameID: =PORTRAIT_DISPLAY'
W '    }'
W '    *Option: LANDSCAPE_CC270'
W '    {'
W '        *rcNameID: =LANDSCAPE_DISPLAY'
W '    }'
W '}'
W ''
W '*Feature: InputBin'
W '{'
W '    *rcNameID: =PAPER_SOURCE_DISPLAY'
W '    *DefaultOption: FORMSOURCE'
W '    *ConcealFromUI?: TRUE'
W '    *Option: FORMSOURCE'
W '    {'
W '        *rcNameID: =AUTO_DISPLAY'
W '    }'
W '}'
W ''
W '*Feature: Resolution'
W '{'
W '    *rcNameID: =RESOLUTION_DISPLAY'
W '    *DefaultOption: Option1'
W '    *Option: Option1'
W '    {'
W '        *Name: "600 dpi"'
W '        *DPI: PAIR(600, 600)'
W '        *TextDPI: PAIR(600, 600)'
W '        *SpotDiameter: 100'
W '        *Command: CmdBeginRaster { *Cmd : "<1B>*v7S<1B>*r1A" }'
W '        *Command: CmdEndRaster { *Cmd : "<1B>*rC" }'
W '        *Command: CmdSendBlockData { *Cmd : "<1B>*b" %d{NumOfDataBytes}"W" }'
W '    }'
W '}'
W ''
W '*Feature: PaperSize'
W '{'
W '    *rcNameID: =PAPER_SIZE_DISPLAY'
W '    *DefaultOption: A4'
foreach ($s in $Sizes) {
    $w = Units $s[2]; $h = Units $s[3]
    W ('    *Option: ' + $s[0])
    W '    {'
    if ($s[1]) {
        W ('        *Name: "' + $s[1] + '"')
        W ("        *PageDimensions: PAIR($w, $h)")
    } else {
        W '        *rcNameID: =RCID_DMPAPER_SYSTEM_NAME'
    }
    W ("        *PrintableArea: PAIR($w, $h)")
    W '        *PrintableOrigin: PAIR(0, 0)'
    W '        *CursorOrigin: PAIR(0, 0)'
    W '    }'
}
W '    *Option: CUSTOMSIZE'
W '    {'
W '        *rcNameID: =USER_DEFINED_SIZE_DISPLAY'
W '        *MinSize: PAIR(1200, 1200)'
W '        *MaxSize: PAIR(154800, 154800)'
W '        *MaxPrintableWidth: 154800'
W '        *MinLeftMargin: 0'
W '        *CenterPrintable?: FALSE'
W '        *CustCursorOriginX: %d{0}'
W '        *CustCursorOriginY: %d{0}'
W '        *CustPrintableOriginX: %d{0}'
W '        *CustPrintableOriginY: %d{0}'
W '        *CustPrintableSizeX: %d{PhysPaperWidth}'
W '        *CustPrintableSizeY: %d{PhysPaperLength}'
W '    }'
W '}'
W ''
W '*Feature: ColorMode'
W '{'
W '    *rcNameID: =COLOR_PRINTING_MODE_DISPLAY'
W '    *DefaultOption: 24bpp'
W '    *ConcealFromUI?: TRUE'
W '    *Option: 24bpp'
W '    {'
W '        *rcNameID: =24BPP_DISPLAY'
W '        *DevNumOfPlanes: 1'
W '        *DevBPP: 24'
W '        *DrvBPP: 24'
W '    }'
W '}'
W ''
W '*Command: CmdCR { *Cmd : "<0D>" }'
W '*Command: CmdLF { *Cmd : "<0A>" }'
W '*Command: CmdFF { *Cmd : "<0C>" }'

[IO.File]::WriteAllText($Out, (($l -join "`r`n") + "`r`n"), [Text.Encoding]::ASCII)
Write-Host "gen-printer-gpd: $Out ($($Sizes.Count) sizes + custom)"
