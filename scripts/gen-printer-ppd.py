"""Writes the PPD of the printer driver package "Docura PDF Driver" (#31).

    python scripts/gen-printer-ppd.py

writes apps/desktop-tauri/src-tauri/printer-driver/DocuraPDF.ppd (ASCII,
CRLF).
The PPD is committed; this script is the place to change the list of
sizes. apps/desktop-tauri/src-tauri/tests/printer_driver.rs checks the
result against its own list (exact sizes, PPD syntax, converter). After a
change: bump DriverVer in docurapdf.inf, rebuild and re-sign the package.
"""
import os

# (keyword, translation, width_pt, height_pt)
sizes = [
    ("A0", "A0 841 x 1189 mm", 2384, 3370),
    ("A1", "A1 594 x 841 mm", 1684, 2384),
    ("A2", "A2 420 x 594 mm", 1191, 1684),
    ("A3", "A3 297 x 420 mm", 842, 1191),
    ("A4", "A4 210 x 297 mm", 595, 842),
    ("A5", "A5 148 x 210 mm", 420, 595),
    ("A6", "A6 105 x 148 mm", 297, 420),
    ("ISOB1", "B1 (ISO) 707 x 1000 mm", 2004, 2835),
    ("ISOB2", "B2 (ISO) 500 x 707 mm", 1417, 2004),
    ("ISOB3", "B3 (ISO) 353 x 500 mm", 1001, 1417),
    ("ISOB4", "B4 (ISO) 250 x 353 mm", 709, 1001),
    ("ISOB5", "B5 (ISO) 176 x 250 mm", 499, 709),
    ("B4", "B4 (JIS) 257 x 364 mm", 729, 1032),
    ("B5", "B5 (JIS) 182 x 257 mm", 516, 729),
    ("Letter", "Letter 8.5 x 11 in", 612, 792),
    ("Legal", "Legal 8.5 x 14 in", 612, 1008),
    ("Executive", "Executive 7.25 x 10.5 in", 522, 756),
    ("Statement", "Statement 5.5 x 8.5 in", 396, 612),
    ("Tabloid", "Tabloid (ANSI B) 11 x 17 in", 792, 1224),
    ("Ledger", "Ledger 17 x 11 in", 1224, 792),
    ("AnsiC", "ANSI C 17 x 22 in", 1224, 1584),
    ("AnsiD", "ANSI D 22 x 34 in", 1584, 2448),
    ("AnsiE", "ANSI E 34 x 44 in", 2448, 3168),
    ("ARCHA", "Arch A 9 x 12 in", 648, 864),
    ("ARCHB", "Arch B 12 x 18 in", 864, 1296),
    ("ARCHC", "Arch C 18 x 24 in", 1296, 1728),
    ("ARCHD", "Arch D 24 x 36 in", 1728, 2592),
    ("ARCHE1", "Arch E1 30 x 42 in", 2160, 3024),
    ("ARCHE", "Arch E 36 x 48 in", 2592, 3456),
]

model = "Docura PDF Driver"
pcfile = "DOCURA.PPD"

out = []
w = out.append
w('*PPD-Adobe: "4.3"')
w('')
w('*% Docura PDF virtual printer (https://github.com/InfinityRed-Code/Docura)')
w('*% Data file of the v4 driver package "Docura PDF Driver". Rendering is')
w('*% done by the "Microsoft PS Class Driver" (RequiredClass in the')
w('*% manifest); this file only describes the device: every ISO, ANSI and')
w('*% architectural size up to A0 / ARCH E, free sizes up to 200 x 200 in,')
w('*% no unprintable margin, colour. Derived from MSxpsPS.ppd of Windows.')
w('*% Checked by apps/desktop-tauri/src-tauri/tests/printer_driver.rs.')
w('*% Keep it ASCII-only with CRLF line ends.')
w('')
w('*FileVersion:           "1.0"')
w('*FormatVersion:         "4.3"')
w('*LanguageEncoding:      ISOLatin1')
w('*LanguageVersion:       English')
w('*Manufacturer:          "Docura"')
w(f'*ModelName:             "{model}"')
w(f'*NickName:              "{model}"')
w(f'*PCFileName:            "{pcfile}"')
w(f'*Product:               "({model})"')
w('*PSVersion:             "(3010.01) 1"')
w(f'*ShortNickName:         "{model}"')
w('')
w('*MSIsXPSDriver: True')
w('*MSXPSMaxCopies: "999"')
w('*LanguageLevel: "3"')
w('*ColorDevice: True')
w('*DefaultColorSpace: RGB')
w('*TTRasterizer: Type42')
w('')
w('*MSPrintSchemaPrivateNamespaceURI: "http://schemas.microsoft.com/windows/2006/06/printing/printschemakeywords/MSxpsPS"')
w('')
w('*%' + '*' * 78)
w('*%                              Resolution')
w('*%' + '*' * 78)
w('')
w('*OpenUI *Resolution/Resolution: PickOne')
w('*OrderDependency: 10 PageSetup *Resolution')
w('*DefaultResolution: 600dpi')
w('*Resolution 300dpi:   "<< /HWResolution [300 300] >> setpagedevice"')
w('*Resolution 600dpi:   "<< /HWResolution [600 600] >> setpagedevice"')
w('*CloseUI: *Resolution')
w('')
w('*%' + '*' * 78)
w('*%                            Paper Size')
w('*%' + '*' * 78)
w('')
w('*% Page Size')
w('*OpenUI *PageSize: PickOne')
w('*OrderDependency: 40 PageSetup *PageSize')
w('*DefaultPageSize: Letter')
for kw, tr, wd, ht in sizes:
    key = f'*PageSize {kw}/{tr}:'
    w(f'{key:<48} "featurebegin{{<< /PageSize [{wd} {ht}] >> setpagedevice}}featurecleanup"')
w('*CloseUI: *PageSize')
w('')
w('*% Page Region')
w('*OpenUI *PageRegion: PickOne')
w('*OrderDependency: 40 PageSetup *PageRegion')
w('*DefaultPageRegion: Letter')
for kw, tr, wd, ht in sizes:
    key = f'*PageRegion {kw}/{tr}:'
    w(f'{key:<48} "featurebegin{{<< /PageSize [{wd} {ht}] >> setpagedevice}}featurecleanup"')
w('*CloseUI: *PageRegion')
w('')
w('*% No unprintable margin: the whole page is imageable.')
w('*DefaultImageableArea: Letter')
for kw, tr, wd, ht in sizes:
    key = f'*ImageableArea {kw}/{tr}:'
    w(f'{key:<48} "0 0 {wd} {ht}"')
w('')
w('*% Paper Dimension')
w('*DefaultPaperDimension: Letter')
for kw, tr, wd, ht in sizes:
    key = f'*PaperDimension {kw}/{tr}:'
    w(f'{key:<48} "{wd} {ht}"')
w('')
w('*% Free sizes: 1 x 1 in up to 200 x 200 in (the largest page PDF allows')
w('*% without UserUnit), no margins.')
w('*VariablePaperSize: True')
w('*HWMargins: 0 0 0 0')
w('*MaxMediaWidth: "14400"')
w('*MaxMediaHeight: "14400"')
w('*CenterRegistered: False')
w('*CustomPageSize True: "pop pop pop << /PageSize [5 -2 roll] /ImagingBBox null >> setpagedevice"')
w('*ParamCustomPageSize Width: 1 points 72 14400')
w('*ParamCustomPageSize Height: 2 points 72 14400')
w('*ParamCustomPageSize WidthOffset: 3 points 0 0')
w('*ParamCustomPageSize HeightOffset: 4 points 0 0')
w('*ParamCustomPageSize Orientation: 5 int 0 3')
w('')
w('*LandscapeOrientation: Plus90')
w('*RequiresPageRegion All: True')
w('')
w('*%' + '*' * 78)
w('*%                             Orientation')
w('*%' + '*' * 78)
w('*OpenUI *PageOrientation: PickOne')
w('*DefaultPageOrientation: Portrait')
w('*PageOrientation Portrait: ""')
w('*PageOrientation Landscape: ""')
w('*CloseUI: *PageOrientation')
w('')
w('*MSPrintSchemaKeywordMap: PageOrientation  *PageOrientation')
w('*MSPrintSchemaKeywordMap: PageOrientation Portrait *PageOrientation Portrait')
w('*MSPrintSchemaKeywordMap: PageOrientation Landscape *PageOrientation Landscape')
w('')
w('*%' + '*' * 78)
w('*%                            Media Type')
w('*%' + '*' * 78)
w('*OpenUI *MediaType: PickOne')
w('*DefaultMediaType: Plain')
w('*MediaType Plain: ""')
w('*CloseUI: *MediaType')
w('')
w('*MSPrintSchemaKeywordMap: PageMediaType  *MediaType')
w('*MSPrintSchemaKeywordMap: PageMediaType Plain  *MediaType Plain')
w('')
w('*%' + '*' * 78)
w('*%                              N-up')
w('*%' + '*' * 78)
w('*OpenUI *NUp: PickOne')
w('*DefaultNUp: 1')
w('*NUp 1: ""')
w('*NUp 2: ""')
w('*NUp 4: ""')
w('*NUp 6: ""')
w('*NUp 9: ""')
w('*NUp 16: ""')
w('*CloseUI: *NUp')
w('')
w('*MSPrintSchemaKeywordMap: DocumentNUp    *NUp')
w('')
w('*% End of DocuraPDF.ppd')

text = "\r\n".join(out) + "\r\n"
assert text.isascii()
target = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "apps", "desktop-tauri", "src-tauri", "printer-driver", "DocuraPDF.ppd")
with open(target, "wb") as f:
    f.write(text.encode("ascii"))
print(f"wrote {os.path.normpath(target)} ({len(sizes)} sizes)")
