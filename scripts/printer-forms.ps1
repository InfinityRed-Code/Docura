<#
  Lists the paper forms of the local print server, and removes the ones the
  XPS prototype drivers of issue #50 registered with broken names.

  Background: a v4 GPD driver whose paper options carry plain *Name texts
  makes Windows add a form per option to the print server's form database;
  the name ends up encoded wrongly (the ASCII bytes read as UTF-16, e.g.
  "Letter" becomes "敌瑴牥"). Such forms stay after the driver is removed and
  show up in the paper list of other printers ("Docura PDF").

    powershell -ExecutionPolicy Bypass -File scripts\printer-forms.ps1             (list)
    powershell -ExecutionPolicy Bypass -File scripts\printer-forms.ps1 -RemoveBroken  (needs administrator rights)

  -RemoveBroken deletes only forms whose name is exactly such a misread of
  ASCII text (every character a pair of printable ASCII bytes); a real
  name in Chinese or Japanese is never of that kind in full.

  Keep this file ASCII-only.
#>
param([switch] $RemoveBroken, [string[]] $Remove = @(), [string] $Log = '')

$ErrorActionPreference = 'Stop'
Add-Type -Namespace DocuraForms -Name Native -MemberDefinition @'
[StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
public struct FORM_INFO_1 {
    public uint Flags;
    public IntPtr pName;
    public int cx; public int cy;
    public int left; public int top; public int right; public int bottom;
}
[DllImport("winspool.drv", CharSet = CharSet.Unicode, SetLastError = true)]
public static extern bool OpenPrinterW(string name, out IntPtr h, IntPtr defaults);
[DllImport("winspool.drv", CharSet = CharSet.Unicode, SetLastError = true)]
public static extern bool EnumFormsW(IntPtr h, uint level, IntPtr buf, uint cb, out uint needed, out uint returned);
[DllImport("winspool.drv", CharSet = CharSet.Unicode, SetLastError = true)]
public static extern bool DeleteFormW(IntPtr h, string name);
[DllImport("winspool.drv", SetLastError = true)]
public static extern bool ClosePrinter(IntPtr h);

public static System.Collections.Generic.List<object[]> List(IntPtr h) {
    var res = new System.Collections.Generic.List<object[]>();
    uint need, ret;
    EnumFormsW(h, 1, IntPtr.Zero, 0, out need, out ret);
    IntPtr buf = Marshal.AllocHGlobal((int)need);
    try {
        if (!EnumFormsW(h, 1, buf, need, out need, out ret)) return res;
        int size = Marshal.SizeOf(typeof(FORM_INFO_1));
        for (int i = 0; i < ret; i++) {
            var f = (FORM_INFO_1)Marshal.PtrToStructure(new IntPtr(buf.ToInt64() + (long)i * size), typeof(FORM_INFO_1));
            res.Add(new object[] { f.Flags, Marshal.PtrToStringUni(f.pName), f.cx / 1000.0, f.cy / 1000.0 });
        }
    } finally { Marshal.FreeHGlobal(buf); }
    return res;
}
'@

function Write-Line([string] $m) { Write-Host $m; if ($Log) { Add-Content -LiteralPath $Log -Value $m -Encoding UTF8 } }

# A name made of ASCII text read as UTF-16: each character is two printable
# ASCII bytes (the last may be a single byte: low byte printable, high 0).
function Test-Broken([string] $n) {
    # Whatever followed the text in memory may trail it (seen: U+0007).
    $n = $n.TrimEnd([char[]](0..31 | ForEach-Object { [char]$_ }))
    if (-not $n) { return $false }
    foreach ($c in $n.ToCharArray()) {
        $v = [int]$c
        $lo = $v -band 0xFF; $hi = $v -shr 8
        $ok = ($lo -ge 0x20 -and $lo -le 0x7E) -and (($hi -ge 0x20 -and $hi -le 0x7E) -or $hi -eq 0)
        if (-not $ok) { return $false }
    }
    # A garbled name may end with one plain character (odd length).
    # Plain ASCII names (high bytes all 0) are fine.
    return [bool]($n.ToCharArray() | Where-Object { [int]$_ -gt 0xFF })
}

$h = [IntPtr]::Zero
if (-not [DocuraForms.Native]::OpenPrinterW([NullString]::Value, [ref]$h, [IntPtr]::Zero)) { throw "cannot open the print server ($([Runtime.InteropServices.Marshal]::GetLastWin32Error()))" }
try {
    $forms = [DocuraForms.Native]::List($h)
    Write-Line "forms: $($forms.Count)"
    $flagName = @{ 0 = 'user'; 1 = 'builtin'; 2 = 'printer' }
    foreach ($f in $forms | Where-Object { $_[0] -ne 1 }) {
        $broken = Test-Broken $f[1]
        Write-Line ("{0,-8} {1,-40} {2} x {3} mm{4}" -f $flagName[[int]$f[0]], $f[1], [math]::Round($f[2]), [math]::Round($f[3]), $(if ($broken) { '  BROKEN' } else { '' }))
        if ($Remove -ccontains $f[1]) { $broken = $true }
        if ($broken -and $RemoveBroken) {
            if ([DocuraForms.Native]::DeleteFormW($h, $f[1])) { Write-Line "  removed" }
            else { Write-Line "  not removed: error $([Runtime.InteropServices.Marshal]::GetLastWin32Error())" }
        }
    }
} finally { [void][DocuraForms.Native]::ClosePrinter($h) }
