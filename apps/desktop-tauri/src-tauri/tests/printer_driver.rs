//! Checks on the printer driver package "Docura PDF Driver" (issues #31,
//! #50, `printer-driver/`): INF, manifest, GPD and pipeline agree with each
//! other, with the build and setup scripts and with Windows' rules for v4
//! drivers; the GPD offers every expected paper size with names Windows
//! shows correctly, and free sizes. No driver is installed here (that needs
//! administrator rights, see docs/printer-driver.md and
//! docs/free-page-sizes.md).

const INF: &str = include_str!("../printer-driver/docurapdf.inf");
const MANIFEST: &str = include_str!("../printer-driver/DocuraPDF-manifest.ini");
const GPD: &str = include_str!("../printer-driver/DocuraPDF.gpd");
const PIPELINE: &str = include_str!("../printer-driver/DocuraPDF-pipelineconfig.xml");
const BUILD_SCRIPT: &str = include_str!("../../../../scripts/build-printer-driver.ps1");
const SETUP_SCRIPT: &str = include_str!("../nsis/printer-setup.ps1");

/// Hardware ID / PrinterDriverID of the package since 1.6: kept, so that
/// Windows updates the PPD package of 1.8 in place.
const DRIVER_ID: &str = "{4CADAB08-9371-4D8D-A678-EF8208CB3D6E}";

const MM: f64 = 72.0 / 25.4;
const IN: f64 = 72.0;

/// Every size the driver must offer: GPD option keyword, whether Windows
/// has it as a standard size (then it carries the system name), exact size
/// in points.
fn expected_sizes() -> Vec<(&'static str, bool, f64, f64)> {
    vec![
        ("DocuraA0", false, 841.0 * MM, 1189.0 * MM),
        ("DocuraA1", false, 594.0 * MM, 841.0 * MM),
        ("A2", true, 420.0 * MM, 594.0 * MM),
        ("A3", true, 297.0 * MM, 420.0 * MM),
        ("A4", true, 210.0 * MM, 297.0 * MM),
        ("A5", true, 148.0 * MM, 210.0 * MM),
        ("A6", true, 105.0 * MM, 148.0 * MM),
        ("DocuraISOB1", false, 707.0 * MM, 1000.0 * MM),
        ("DocuraISOB2", false, 500.0 * MM, 707.0 * MM),
        ("DocuraISOB3", false, 353.0 * MM, 500.0 * MM),
        ("DocuraISOB4", false, 250.0 * MM, 353.0 * MM),
        ("DocuraISOB5", false, 176.0 * MM, 250.0 * MM),
        ("B4", true, 257.0 * MM, 364.0 * MM),
        ("B5", true, 182.0 * MM, 257.0 * MM),
        ("LETTER", true, 8.5 * IN, 11.0 * IN),
        ("LEGAL", true, 8.5 * IN, 14.0 * IN),
        ("EXECUTIVE", true, 7.25 * IN, 10.5 * IN),
        ("STATEMENT", true, 5.5 * IN, 8.5 * IN),
        ("TABLOID", true, 11.0 * IN, 17.0 * IN),
        ("LEDGER", true, 17.0 * IN, 11.0 * IN),
        ("CSHEET", true, 17.0 * IN, 22.0 * IN),
        ("DSHEET", true, 22.0 * IN, 34.0 * IN),
        ("ESHEET", true, 34.0 * IN, 44.0 * IN),
        ("DocuraARCHA", false, 9.0 * IN, 12.0 * IN),
        ("DocuraARCHB", false, 12.0 * IN, 18.0 * IN),
        ("DocuraARCHC", false, 18.0 * IN, 24.0 * IN),
        ("DocuraARCHD", false, 24.0 * IN, 36.0 * IN),
        ("DocuraARCHE1", false, 30.0 * IN, 42.0 * IN),
        ("DocuraARCHE", false, 36.0 * IN, 48.0 * IN),
    ]
}

// ------------------------------------------------------------------ GPD

/// One option of a GPD feature: keyword and its `*Key: value` lines.
#[derive(Debug)]
struct GpdOption {
    keyword: String,
    entries: Vec<(String, String)>,
}

impl GpdOption {
    fn get(&self, key: &str) -> Option<&str> {
        self.entries
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }
}

/// The options of `*Feature: name` (one level of nesting, which is all the
/// GPD uses).
fn feature_options(name: &str) -> Vec<GpdOption> {
    let lines: Vec<&str> = GPD.split("\r\n").collect();
    let start = lines
        .iter()
        .position(|l| l.trim() == format!("*Feature: {name}"))
        .unwrap_or_else(|| panic!("no feature {name}"));
    let mut out = Vec::new();
    let mut depth = 0;
    let mut current: Option<GpdOption> = None;
    for l in &lines[start + 1..] {
        let t = l.trim();
        match t {
            "{" => depth += 1,
            "}" => {
                depth -= 1;
                if depth == 1 {
                    out.extend(current.take());
                }
                if depth == 0 {
                    break;
                }
            }
            _ if depth == 1 && t.starts_with("*Option:") => {
                current = Some(GpdOption {
                    keyword: t["*Option:".len()..].trim().to_string(),
                    entries: Vec::new(),
                });
            }
            _ if depth == 2 => {
                if let (Some(o), Some((k, v))) = (current.as_mut(), t.split_once(':')) {
                    o.entries.push((k.trim().to_string(), v.trim().to_string()));
                }
            }
            _ => {}
        }
    }
    out
}

fn pair(v: &str) -> (f64, f64) {
    let inner = v
        .trim()
        .strip_prefix("PAIR(")
        .and_then(|s| s.strip_suffix(')'))
        .unwrap_or_else(|| panic!("not a PAIR: {v}"));
    let (a, b) = inner.split_once(',').unwrap();
    (a.trim().parse().unwrap(), b.trim().parse().unwrap())
}

#[test]
fn gpd_header_has_what_makes_windows_read_it_right() {
    assert!(GPD.is_ascii(), "the GPD must be ASCII");
    assert!(
        !GPD.replace("\r\n", "").contains('\n'),
        "CRLF line ends only"
    );
    for line in [
        "*ModelName:      \"Docura PDF Driver\"",
        "*Include:        \"StdNames.gpd\"",
        // Without it the configuration module reads *Name as UTF-16 and
        // registers forms with garbled names in the form database.
        "*CodePage:       1252",
        "*ResourceDLL:    \"unires.dll\"",
        "*MasterUnits:    PAIR(1200, 1200)",
        "*IsXPSDriver?:   TRUE",
        // Without raster commands Windows refuses to make a queue with the
        // driver (0x800703EB).
        "*Command: CmdBeginRaster",
        "*Command: CmdSendBlockData",
    ] {
        assert!(GPD.contains(line), "GPD lacks {line}");
    }
}

#[test]
fn gpd_offers_every_iso_ansi_and_architectural_size_with_proper_names() {
    let options = feature_options("PaperSize");
    let expected = expected_sizes();
    let fixed: Vec<&GpdOption> = options
        .iter()
        .filter(|o| o.keyword != "CUSTOMSIZE")
        .collect();
    assert_eq!(
        fixed.iter().map(|o| o.keyword.as_str()).collect::<Vec<_>>(),
        expected.iter().map(|e| e.0).collect::<Vec<_>>()
    );
    for (o, (name, standard, w, h)) in fixed.iter().zip(expected) {
        // Within 1 pt of the exact size, no unprintable margin.
        let (pw, ph) = pair(o.get("*PrintableArea").unwrap());
        let (pw, ph) = (pw / 1200.0 * 72.0, ph / 1200.0 * 72.0);
        assert!(
            (pw - w).abs() <= 1.0 && (ph - h).abs() <= 1.0,
            "{name}: {pw:.1} x {ph:.1} is not {w:.1} x {h:.1}"
        );
        assert_eq!(o.get("*PrintableOrigin"), Some("PAIR(0, 0)"), "{name}");
        if standard {
            // Windows' own size: its system name, in the language of Windows.
            assert_eq!(
                o.get("*rcNameID"),
                Some("=RCID_DMPAPER_SYSTEM_NAME"),
                "{name}"
            );
            assert!(
                o.get("*Name").is_none() && o.get("*PageDimensions").is_none(),
                "{name}"
            );
        } else {
            let n = o
                .get("*Name")
                .unwrap_or_else(|| panic!("{name} has no name"));
            assert!(
                n.starts_with('"') && n.ends_with('"') && !n.contains('<'),
                "{name}: plain ASCII name, not hex: {n}"
            );
            assert_eq!(o.get("*PageDimensions"), o.get("*PrintableArea"), "{name}");
        }
    }
    let default = GPD
        .lines()
        .skip_while(|l| l.trim() != "*Feature: PaperSize")
        .find_map(|l| l.trim().strip_prefix("*DefaultOption:"))
        .unwrap()
        .trim();
    assert_eq!(default, "A4");
}

#[test]
fn gpd_offers_free_sizes_as_large_as_a_devmode_holds() {
    let options = feature_options("PaperSize");
    let custom = options
        .iter()
        .find(|o| o.keyword == "CUSTOMSIZE")
        .expect("CUSTOMSIZE option");
    // dmPaperWidth/Length are tenths of a millimetre in a 16-bit number:
    // 3276.7 mm, 154 800 master units at 1200 dpi.
    assert_eq!(custom.get("*MaxSize"), Some("PAIR(154800, 154800)"));
    assert_eq!(custom.get("*MinLeftMargin"), Some("0"));
    assert_eq!(custom.get("*CustPrintableOriginX"), Some("%d{0}"));
    assert_eq!(
        custom.get("*CustPrintableSizeX"),
        Some("%d{PhysPaperWidth}")
    );
    for (name, _, w, h) in expected_sizes() {
        let units = |pt: f64| pt / 72.0 * 1200.0;
        assert!(
            units(w) <= 154_800.0 && units(h) <= 154_800.0,
            "{name} fits"
        );
    }
}

#[cfg(windows)]
#[test]
fn gpd_is_what_the_generator_writes() {
    let script = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../scripts/gen-printer-gpd.ps1"
    );
    let out = std::env::temp_dir().join(format!("docura-gpd-{}.gpd", std::process::id()));
    let status = std::process::Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
            script,
            "-Out",
        ])
        .arg(&out)
        .env_remove("PSModulePath")
        .output()
        .expect("powershell");
    assert!(
        status.status.success(),
        "{}",
        String::from_utf8_lossy(&status.stderr)
    );
    let written = std::fs::read_to_string(&out)
        .unwrap()
        .replace("DocuraPDF.gpd", "")
        .replace(&out.file_name().unwrap().to_string_lossy().to_string(), "");
    let _ = std::fs::remove_file(&out);
    assert_eq!(
        written,
        GPD.replace("DocuraPDF.gpd", ""),
        "regenerate printer-driver/DocuraPDF.gpd with scripts/gen-printer-gpd.ps1"
    );
}

// ------------------------------------------- INF, manifest, pipeline, build

fn ini_value<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    text.lines().find_map(|l| {
        l.split(';')
            .next()
            .unwrap()
            .trim()
            .strip_prefix(key)?
            .trim_start()
            .strip_prefix('=')
            .map(str::trim)
    })
}

/// Lines of an INF section, without comments and blank lines.
fn inf_section<'a>(name: &str) -> Vec<&'a str> {
    let header = format!("[{name}]");
    let mut lines = INF.lines().skip_while(|l| l.trim() != header);
    assert!(lines.next().is_some(), "INF has no {header}");
    lines
        .take_while(|l| !l.trim_start().starts_with('['))
        .map(|l| l.split(';').next().unwrap().trim())
        .filter(|l| !l.is_empty())
        .collect()
}

const FILES: [&str; 3] = [
    "DocuraPDF.gpd",
    "DocuraPDF-manifest.ini",
    "DocuraPDF-pipelineconfig.xml",
];

#[test]
fn inf_is_a_v4_printer_package_with_exactly_our_files() {
    assert!(INF.is_ascii() && MANIFEST.is_ascii() && PIPELINE.is_ascii());
    let version = inf_section("Version").join("\n");
    for line in [
        "Class=Printer",
        "ClassGUID={4D36E979-E325-11CE-BFC1-08002BE10318}",
        "CatalogFile=docurapdf.cat",
        "ClassVer=4.0",
        "PnpLockdown=1",
    ] {
        assert!(version.contains(line), "[Version] lacks {line}");
    }
    let ver = ini_value(&version, "DriverVer").unwrap();
    let (date, number) = ver.split_once(',').unwrap();
    assert_eq!(date.split('/').count(), 3, "DriverVer date mm/dd/yyyy");
    let parts: Vec<u32> = number.split('.').map(|p| p.parse().unwrap()).collect();
    assert_eq!(parts.len(), 4, "DriverVer version a.b.c.d");
    // Newer than the PPD package of 1.8 (1.0.0.x), so Windows takes it.
    assert!(parts[0] >= 2, "{number}");
    // x64 only: other architectures take only WHQL-signed packages.
    assert_eq!(inf_section("Manufacturer"), ["%Provider%=Docura,NTamd64"]);
    let models = inf_section("Docura.NTamd64");
    assert_eq!(models.len(), 1);
    let (name, install) = models[0].split_once('=').unwrap();
    assert_eq!(name.trim(), "\"Docura PDF Driver\"");
    let (section, hwid) = install.trim().split_once(',').unwrap();
    assert_eq!(section, "DOCURA_PDF");
    assert_eq!(
        hwid, DRIVER_ID,
        "the same driver as before, updated in place"
    );
    assert_eq!(Some(hwid), ini_value(MANIFEST, "PrinterDriverID"));
    assert_eq!(inf_section("DOCURA_PDF"), ["CopyFiles=DOCURA_PDF_FILES"]);
    assert_eq!(inf_section("DOCURA_PDF_FILES"), FILES);
    let disk: Vec<&str> = inf_section("SourceDisksFiles")
        .iter()
        .map(|l| l.split('=').next().unwrap().trim())
        .collect();
    assert_eq!(disk, FILES);
    assert_eq!(inf_section("DestinationDirs"), ["DefaultDestDir=66000"]);
    // Directives a v4 INF must not use (Microsoft, "V4 Driver INF").
    for bad in [
        "DriverIsolation",
        "Include=",
        "Needs=",
        "PackageAware",
        "DataFile=",
        "DriverFile=",
    ] {
        assert!(!INF.contains(bad), "the INF must not use {bad}");
    }
    // The build script packs and hashes exactly these files plus the INF,
    // and the setup script expects them plus the catalog.
    assert!(BUILD_SCRIPT.contains("$Files = @('docurapdf.inf', 'DocuraPDF-manifest.ini', 'DocuraPDF.gpd', 'DocuraPDF-pipelineconfig.xml')"));
    assert!(BUILD_SCRIPT.contains("$Catalog = 'docurapdf.cat'"));
    assert!(SETUP_SCRIPT.contains("$OwnFiles    = @('docurapdf.inf', 'docurapdf.cat', 'DocuraPDF-manifest.ini', 'DocuraPDF.gpd', 'DocuraPDF-pipelineconfig.xml')"));
    assert!(SETUP_SCRIPT.contains("$OwnInf      = 'docurapdf.inf'"));
}

#[test]
fn manifest_names_the_gpd_and_windows_files_and_the_pipeline_is_empty() {
    assert_eq!(ini_value(MANIFEST, "DataFile"), Some("DocuraPDF.gpd"));
    assert_eq!(
        ini_value(MANIFEST, "RequiredFiles"),
        Some("UNIRES.DLL,STDNAMES.GPD")
    );
    assert_eq!(
        ini_value(MANIFEST, "RequiredClass"),
        None,
        "no class driver behind it any more"
    );
    assert_eq!(
        ini_value(MANIFEST, "DriverCategory"),
        Some("PrintFax.Printer")
    );
    // No filter: the job reaches the port as XPS, Docura converts it.
    let body: String = PIPELINE
        .lines()
        .filter(|l| {
            !l.trim_start().starts_with("<!--")
                && !l.trim_start().starts_with("<?xml")
                && !l.contains("-->")
        })
        .collect::<Vec<_>>()
        .join("");
    assert_eq!(body.trim(), "<Filters />");
    // No code of our own: no DLL in the package (unires.dll is Windows').
    assert!(!INF.to_lowercase().contains(".dll"));
}

#[test]
fn signing_is_limited_to_the_certificates_the_setup_trusts() {
    let list = SETUP_SCRIPT
        .lines()
        .find(|l| l.starts_with("$TrustedSigners = @("))
        .expect("printer-setup.ps1 lists the trusted signers");
    let thumbs: Vec<&str> = list
        .split('\'')
        .filter(|t| t.len() == 40 && t.chars().all(|c| c.is_ascii_hexdigit()))
        .collect();
    assert!(!thumbs.is_empty(), "{list}");
    assert!(BUILD_SCRIPT.contains("$TrustedSigners of nsis/printer-setup.ps1"));
    assert!(thumbs.iter().all(|t| *t == t.to_uppercase()));
}

#[test]
fn the_setup_removes_only_old_forms_that_duplicate_windows_sizes() {
    let start = SETUP_SCRIPT
        .find("$OldPpdForms = @(")
        .expect("list of old forms");
    // The list ends with the last name and the closing parenthesis (line ends
    // may be CRLF in a Windows checkout, so no search for a blank line).
    let list = &SETUP_SCRIPT[start..start + SETUP_SCRIPT[start..].find("')").unwrap() + 1];
    let names: Vec<&str> = list.split('\'').skip(1).step_by(2).collect();
    assert_eq!(names.len(), 16);
    // The forms of the sizes the GPD names itself stay: same names.
    for kept in [
        "A0 841 x 1189 mm",
        "B1 (ISO) 707 x 1000 mm",
        "Arch D 24 x 36 in",
    ] {
        assert!(!names.contains(&kept), "{kept}");
        assert!(GPD.contains(&format!("*Name: \"{kept}\"")), "{kept}");
    }
}
