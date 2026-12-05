<#
  Prints from Word and Excel (COM) to a printer and collects each job from
  its file port, for the driver package "Docura PDF Driver" (issue #31):
  which sizes do Office programs get through, named and free?

  Word allows pages up to 55.87 cm (22 in), so the large sizes come from
  Excel (paper numbers of the driver's list).

  Writes <OutDir>\<label>.ps per job and <OutDir>\print-office.json.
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
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$report = @()
$default = (Get-CimInstance Win32_Printer | Where-Object Default).Name

function Wait-Job([string] $Label) {
    $start = Get-Date
    while ((Get-Date) - $start -lt [TimeSpan]::FromMinutes(3)) {
        $jobs = @(Get-PrintJob -PrinterName $Printer -ErrorAction SilentlyContinue)
        if ($jobs.Count -eq 0 -and (Test-Path -LiteralPath $PortFile)) {
            $a = (Get-Item -LiteralPath $PortFile).Length
            Start-Sleep -Milliseconds 700
            if ($a -gt 0 -and (Get-Item -LiteralPath $PortFile).Length -eq $a) {
                $file = Join-Path $OutDir "$Label.ps"
                Move-Item -LiteralPath $PortFile -Destination $file -Force
                return $file
            }
        }
        Start-Sleep -Milliseconds 300
    }
    return $null
}

$mm = 72 / 25.4
# Word: label, width, height (mm), orientation (0 portrait, 1 landscape)
$WordPlan = @(
    @{ Label = 'Word-A3';            W = 297; H = 420; O = 0 },
    @{ Label = 'Word-A3-landscape';  W = 420; H = 297; O = 1 },
    @{ Label = 'Word-A4';            W = 210; H = 297; O = 0 },
    @{ Label = 'Word-Custom-300x500'; W = 300; H = 500; O = 0 },
    @{ Label = 'Word-Custom-500x300'; W = 500; H = 300; O = 1 },
    @{ Label = 'Word-Custom-400x550'; W = 400; H = 550; O = 0 },
    @{ Label = 'Word-Custom-123x456'; W = 123; H = 456; O = 0 }
)
# Excel: label, paper number (xlPaperA3 = 8, driver forms from the list)
$ExcelPlan = @(
    @{ Label = 'Excel-A3'; Paper = 8 },
    @{ Label = 'Excel-A0'; Paper = 258 },
    @{ Label = 'Excel-ANSI-E'; Paper = 280 }
)

$word = $null; $excel = $null
try {
    Remove-Item -LiteralPath $PortFile -Force -ErrorAction SilentlyContinue
    $word = New-Object -ComObject Word.Application
    $word.Visible = $false
    $word.DisplayAlerts = 0
    $word.ActivePrinter = $Printer
    foreach ($p in $WordPlan) {
        try {
            $doc = $word.Documents.Add()
            $ps = $doc.PageSetup
            $ps.Orientation = $p.O
            $ps.PageWidth = $p.W * $mm
            $ps.PageHeight = $p.H * $mm
            foreach ($m in 'TopMargin', 'BottomMargin', 'LeftMargin', 'RightMargin') { $ps.$m = 20 }
            $doc.Content.Text = "Docura $($p.Label) $($p.W) x $($p.H) mm"
            $doc.Content.Font.Name = 'Arial'; $doc.Content.Font.Size = 20
            $set = "$([math]::Round($ps.PageWidth / $mm)) x $([math]::Round($ps.PageHeight / $mm)) mm, paper $($ps.PaperSize)"
            $doc.PrintOut([ref]$false)
            $file = Wait-Job $p.Label
            $doc.Close([ref]0)
            $report += [ordered]@{ Label = $p.Label; Expected = "$($p.W) x $($p.H) mm"; WordPage = $set; File = $file }
            Write-Host "print-office: $($p.Label) ($set) -> $file"
        } catch {
            $report += [ordered]@{ Label = $p.Label; Error = $_.Exception.Message }
            Write-Host "print-office: $($p.Label) FAILED: $($_.Exception.Message)"
        }
    }
    $word.Quit([ref]0)
    [void][Runtime.InteropServices.Marshal]::ReleaseComObject($word); $word = $null

    # Excel refuses ActivePrinter for some queues; it starts on the default
    # printer, so make the queue the default for that moment (put back in
    # finally).
    Get-CimInstance Win32_Printer | Where-Object Name -eq $Printer | Invoke-CimMethod -MethodName SetDefaultPrinter | Out-Null
    $excel = New-Object -ComObject Excel.Application
    $excel.Visible = $false
    $excel.DisplayAlerts = $false
    if ($excel.ActivePrinter -notlike "$Printer *") { throw "Excel prints to '$($excel.ActivePrinter)', not '$Printer'" }
    foreach ($p in $ExcelPlan) {
        try {
            $wb = $excel.Workbooks.Add()
            $ws = $wb.Worksheets.Item(1)
            $ws.Range('A1').Value2 = "Docura $($p.Label)"
            $ws.Range('Z80').Value2 = 'Ecke'
            $ws.PageSetup.PaperSize = $p.Paper
            $ws.PageSetup.Zoom = $false
            $ws.PageSetup.FitToPagesWide = 1
            $ws.PageSetup.FitToPagesTall = 1
            $got = $ws.PageSetup.PaperSize
            $ws.PrintOut()
            $file = Wait-Job $p.Label
            $wb.Close($false)
            $report += [ordered]@{ Label = $p.Label; Expected = "paper $($p.Paper)"; ExcelPaper = $got; File = $file }
            Write-Host "print-office: $($p.Label) (paper $got) -> $file"
        } catch {
            $report += [ordered]@{ Label = $p.Label; Error = $_.Exception.Message }
            Write-Host "print-office: $($p.Label) FAILED: $($_.Exception.Message)"
        }
    }
} finally {
    if ($word) { try { $word.Quit([ref]0) } catch { } }
    if ($excel) { try { $excel.Quit() } catch { } }
    if ($default -and (Get-CimInstance Win32_Printer | Where-Object Default).Name -ne $default) {
        Get-CimInstance Win32_Printer | Where-Object Name -eq $default | Invoke-CimMethod -MethodName SetDefaultPrinter | Out-Null
    }
    $report | ConvertTo-Json -Depth 4 | Set-Content -LiteralPath (Join-Path $OutDir 'print-office.json') -Encoding UTF8
}
