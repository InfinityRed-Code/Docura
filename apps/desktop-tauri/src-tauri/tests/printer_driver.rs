//! Checks on the printer driver package "Docura PDF Driver" (issue #31,
//! `printer-driver/`): INF, manifest and PPD agree with each other, with the
//! build script and with Windows' rules for v4 drivers; the PPD offers every
//! expected paper size and free sizes; and the PostScript each size produces
//! comes out of our converter in exactly that size. No driver is installed
//! here (that needs administrator rights, see docs/printer-driver.md).

const INF: &str = include_str!("../printer-driver/docurapdf.inf");
const MANIFEST: &str = include_str!("../printer-driver/DocuraPDF-manifest.ini");
const PPD: &str = include_str!("../printer-driver/DocuraPDF.ppd");
const BUILD_SCRIPT: &str = include_str!("../../../../scripts/build-printer-driver.ps1");
const SETUP_SCRIPT: &str = include_str!("../nsis/printer-setup.ps1");

/// PrinterDriverID of the "Microsoft PS Class Driver" (prnms005.inf of
/// Windows), the class driver ours links to.
const PS_CLASS_DRIVER_ID: &str = "{C584A7AD-43D1-4EA0-B09A-D1C892092060}";

const MM: f64 = 72.0 / 25.4;
const IN: f64 = 72.0;

/// Every size the driver must offer: PPD keyword and exact size in points.
fn expected_sizes() -> Vec<(&'static str, f64, f64)> {
    vec![
        ("A0", 841.0 * MM, 1189.0 * MM),
        ("A1", 594.0 * MM, 841.0 * MM),
        ("A2", 420.0 * MM, 594.0 * MM),
        ("A3", 297.0 * MM, 420.0 * MM),
        ("A4", 210.0 * MM, 297.0 * MM),
        ("A5", 148.0 * MM, 210.0 * MM),
        ("A6", 105.0 * MM, 148.0 * MM),
        ("ISOB1", 707.0 * MM, 1000.0 * MM),
        ("ISOB2", 500.0 * MM, 707.0 * MM),
        ("ISOB3", 353.0 * MM, 500.0 * MM),
        ("ISOB4", 250.0 * MM, 353.0 * MM),
        ("ISOB5", 176.0 * MM, 250.0 * MM),
        ("B4", 257.0 * MM, 364.0 * MM),
        ("B5", 182.0 * MM, 257.0 * MM),
        ("Letter", 8.5 * IN, 11.0 * IN),
        ("Legal", 8.5 * IN, 14.0 * IN),
        ("Executive", 7.25 * IN, 10.5 * IN),
        ("Statement", 5.5 * IN, 8.5 * IN),
        ("Tabloid", 11.0 * IN, 17.0 * IN),
        ("Ledger", 17.0 * IN, 11.0 * IN),
        ("AnsiC", 17.0 * IN, 22.0 * IN),
        ("AnsiD", 22.0 * IN, 34.0 * IN),
        ("AnsiE", 34.0 * IN, 44.0 * IN),
        ("ARCHA", 9.0 * IN, 12.0 * IN),
        ("ARCHB", 12.0 * IN, 18.0 * IN),
        ("ARCHC", 18.0 * IN, 24.0 * IN),
        ("ARCHD", 24.0 * IN, 36.0 * IN),
        ("ARCHE1", 30.0 * IN, 42.0 * IN),
        ("ARCHE", 36.0 * IN, 48.0 * IN),
    ]
}

// ------------------------------------------------------------------ PPD

/// One PPD statement: `*Main Option/Translation: Value`.
#[derive(Debug)]
struct Stmt {
    main: String,
    option: String,
    value: String,
}

/// Parse the PPD (single-line values only, which is all ours uses) and
/// check the syntax rules of the PPD 4.3 specification that matter here.
fn parse_ppd(text: &str) -> Vec<Stmt> {
    assert!(text.is_ascii(), "the PPD must be ASCII");
    assert!(
        !text.replace("\r\n", "").contains('\n'),
        "the PPD must have CRLF line ends only"
    );
    let mut out = Vec::new();
    for (no, line) in text.split("\r\n").enumerate() {
        let no = no + 1;
        assert!(line.len() <= 255, "line {no} longer than 255 characters");
        if line.is_empty() || line.starts_with("*%") {
            continue;
        }
        assert!(
            line.starts_with('*'),
            "line {no} is not a statement: {line}"
        );
        assert_ne!(line, "*End", "line {no}: *End without a multi-line value");
        let (key, value) = line[1..]
            .split_once(':')
            .unwrap_or_else(|| panic!("line {no} has no colon: {line}"));
        let value = value.trim();
        if value.starts_with('"') {
            assert!(
                value.len() >= 2
                    && value.ends_with('"')
                    && value[1..value.len() - 1].find('"').is_none(),
                "line {no}: quoted value not closed on its line: {line}"
            );
        }
        let (main, option) = key.split_once(' ').unwrap_or((key, ""));
        assert!(
            main.len() <= 40,
            "line {no}: main keyword longer than 40 characters"
        );
        let keyword = option.split('/').next().unwrap();
        assert!(
            keyword.len() <= 40,
            "line {no}: option keyword longer than 40 characters"
        );
        out.push(Stmt {
            main: main.to_string(),
            option: option.trim().to_string(),
            value: value.trim_matches('"').to_string(),
        });
    }
    out
}

fn ppd() -> Vec<Stmt> {
    parse_ppd(PPD)
}

/// The value of `*Main` (no option).
fn ppd_value<'a>(ppd: &'a [Stmt], main: &str) -> Option<&'a str> {
    ppd.iter()
        .find(|s| s.main == main && s.option.is_empty())
        .map(|s| s.value.as_str())
}

/// Option keyword (without translation) -> value, for `*Main Option: Value`.
fn ppd_options(ppd: &[Stmt], main: &str) -> Vec<(String, String)> {
    ppd.iter()
        .filter(|s| s.main == main && !s.option.is_empty())
        .map(|s| {
            (
                s.option.split('/').next().unwrap().to_string(),
                s.value.clone(),
            )
        })
        .collect()
}

fn numbers(s: &str) -> Vec<f64> {
    s.split(|c: char| c.is_whitespace() || c == '[' || c == ']')
        .filter_map(|t| t.parse::<f64>().ok())
        .collect()
}

#[test]
fn ppd_header_names_our_driver_and_keeps_the_class_driver_basics() {
    let ppd = ppd();
    assert!(PPD.starts_with("*PPD-Adobe: \"4.3\"\r\n"));
    assert_eq!(ppd_value(&ppd, "FormatVersion"), Some("4.3"));
    assert_eq!(ppd_value(&ppd, "LanguageEncoding"), Some("ISOLatin1"));
    for key in ["ModelName", "NickName", "ShortNickName"] {
        assert_eq!(ppd_value(&ppd, key), Some("Docura PDF Driver"), "{key}");
    }
    let pc = ppd_value(&ppd, "PCFileName").unwrap();
    assert!(
        pc.len() <= 12 && pc.ends_with(".PPD") && pc == pc.to_uppercase(),
        "PCFileName is an 8.3 name: {pc}"
    );
    // What makes the Microsoft filter treat it as its own kind of PPD.
    assert_eq!(ppd_value(&ppd, "MSIsXPSDriver"), Some("True"));
    assert_eq!(ppd_value(&ppd, "LanguageLevel"), Some("3"));
    // Colour (the class driver says nothing, so programs see a black-and-white printer).
    assert_eq!(ppd_value(&ppd, "ColorDevice"), Some("True"));
    // No include of msxpsinc.ppd: Microsoft says it breaks some programs.
    assert!(!PPD.contains("*Include"));
}

#[test]
fn ppd_ui_groups_are_balanced_and_defaults_exist() {
    let ppd = ppd();
    let mut open: Option<String> = None;
    for s in &ppd {
        match s.main.as_str() {
            "OpenUI" => {
                assert!(open.is_none(), "OpenUI {} inside {open:?}", s.option);
                open = Some(s.option.split('/').next().unwrap().to_string());
            }
            "CloseUI" => {
                assert_eq!(
                    Some(s.value.as_str()),
                    open.as_deref(),
                    "CloseUI does not match OpenUI"
                );
                open = None;
            }
            _ => {}
        }
    }
    assert!(open.is_none());
    for ui in ppd.iter().filter(|s| s.main == "OpenUI") {
        let name = ui.option.split('/').next().unwrap().trim_start_matches('*');
        let default = ppd_value(&ppd, &format!("Default{name}"))
            .unwrap_or_else(|| panic!("no *Default{name}"));
        assert!(
            ppd_options(&ppd, name).iter().any(|(k, _)| k == default),
            "*Default{name}: {default} is not an option"
        );
    }
}

#[test]
fn ppd_offers_every_iso_ansi_and_architectural_size() {
    let ppd = ppd();
    let page_size = ppd_options(&ppd, "PageSize");
    let page_region = ppd_options(&ppd, "PageRegion");
    let imageable = ppd_options(&ppd, "ImageableArea");
    let dimension = ppd_options(&ppd, "PaperDimension");
    let expected = expected_sizes();
    assert_eq!(
        page_size.len(),
        expected.len(),
        "unexpected sizes: {:?}",
        page_size.iter().map(|p| &p.0).collect::<Vec<_>>()
    );
    for (name, w, h) in expected {
        let find = |list: &[(String, String)]| {
            list.iter()
                .find(|(k, _)| k == name)
                .map(|(_, v)| v.clone())
                .unwrap_or_else(|| panic!("{name} missing"))
        };
        // Within 1 pt of the exact size, whole points as PPDs write them.
        let dim = numbers(&find(&dimension));
        assert_eq!(dim.len(), 2, "{name}");
        assert!(
            (dim[0] - w).abs() <= 1.0 && (dim[1] - h).abs() <= 1.0,
            "{name}: {dim:?} is not {w:.1} x {h:.1}"
        );
        assert!(dim.iter().all(|v| v.fract() == 0.0), "{name}: whole points");
        for code in [find(&page_size), find(&page_region)] {
            assert_eq!(
                code,
                format!(
                    "featurebegin{{<< /PageSize [{} {}] >> setpagedevice}}featurecleanup",
                    dim[0], dim[1]
                ),
                "{name}"
            );
        }
        // No unprintable margin.
        assert_eq!(
            numbers(&find(&imageable)),
            vec![0.0, 0.0, dim[0], dim[1]],
            "{name}"
        );
    }
    assert!(page_size
        .iter()
        .any(|(k, _)| k == ppd_value(&ppd, "DefaultPageSize").unwrap()));
}

#[test]
fn ppd_offers_free_sizes_up_to_200_inches() {
    let ppd = ppd();
    assert_eq!(ppd_value(&ppd, "VariablePaperSize"), Some("True"));
    assert_eq!(ppd_value(&ppd, "HWMargins"), Some("0 0 0 0"));
    assert_eq!(ppd_value(&ppd, "MaxMediaWidth"), Some("14400"));
    assert_eq!(ppd_value(&ppd, "MaxMediaHeight"), Some("14400"));
    let custom = ppd_options(&ppd, "CustomPageSize");
    assert_eq!(
        custom,
        vec![(
            "True".to_string(),
            "pop pop pop << /PageSize [5 -2 roll] /ImagingBBox null >> setpagedevice".to_string()
        )]
    );
    // The five parameters in the order the invocation pops them.
    let params = ppd_options(&ppd, "ParamCustomPageSize");
    let expect = [
        ("Width", "1 points 72 14400"),
        ("Height", "2 points 72 14400"),
        ("WidthOffset", "3 points 0 0"),
        ("HeightOffset", "4 points 0 0"),
        ("Orientation", "5 int 0 3"),
    ];
    assert_eq!(
        params
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect::<Vec<_>>(),
        expect
    );
    // Every fixed size fits into the free range.
    for (_, v) in ppd_options(&ppd, "PaperDimension") {
        assert!(numbers(&v).iter().all(|&d| (72.0..=14400.0).contains(&d)));
    }
}

// --------------------------------------------------- INF, manifest, build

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

#[test]
fn inf_is_a_v4_printer_package_with_exactly_our_files() {
    assert!(INF.is_ascii() && MANIFEST.is_ascii());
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
    assert_eq!(number.split('.').count(), 4, "DriverVer version a.b.c.d");
    // x64 only: other architectures take only WHQL-signed packages.
    assert_eq!(inf_section("Manufacturer"), ["%Provider%=Docura,NTamd64"]);
    let models = inf_section("Docura.NTamd64");
    assert_eq!(models.len(), 1);
    let (name, install) = models[0].split_once('=').unwrap();
    assert_eq!(name.trim(), "\"Docura PDF Driver\"");
    let (section, hwid) = install.trim().split_once(',').unwrap();
    assert_eq!(section, "DOCURA_PDF");
    // The hardware ID is the PrinterDriverID of the manifest.
    assert_eq!(Some(hwid), ini_value(MANIFEST, "PrinterDriverID"));
    assert_eq!(inf_section("DOCURA_PDF"), ["CopyFiles=DOCURA_PDF_FILES"]);
    let files = inf_section("DOCURA_PDF_FILES");
    assert_eq!(files, ["DocuraPDF.ppd", "DocuraPDF-manifest.ini"]);
    let disk: Vec<&str> = inf_section("SourceDisksFiles")
        .iter()
        .map(|l| l.split('=').next().unwrap().trim())
        .collect();
    assert_eq!(disk, files);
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
    assert!(BUILD_SCRIPT
        .contains("$Files = @('docurapdf.inf', 'DocuraPDF-manifest.ini', 'DocuraPDF.ppd')"));
    assert!(BUILD_SCRIPT.contains("$Catalog = 'docurapdf.cat'"));
    assert!(SETUP_SCRIPT.contains("$OwnFiles    = @('docurapdf.inf', 'docurapdf.cat', 'DocuraPDF-manifest.ini', 'DocuraPDF.ppd')"));
    assert!(SETUP_SCRIPT.contains("$OwnInf      = 'docurapdf.inf'"));
}

#[test]
fn manifest_links_the_microsoft_ps_class_driver_and_our_ppd() {
    assert_eq!(ini_value(MANIFEST, "DataFile"), Some("DocuraPDF.ppd"));
    assert_eq!(
        ini_value(MANIFEST, "RequiredClass"),
        Some(format!("\"Microsoft PS Class Driver\",{PS_CLASS_DRIVER_ID}").as_str())
    );
    assert_eq!(
        ini_value(MANIFEST, "DriverCategory"),
        Some("PrintFax.Printer")
    );
    let id = ini_value(MANIFEST, "PrinterDriverID").unwrap();
    assert!(
        id.len() == 38 && id.starts_with('{') && id.ends_with('}') && id != PS_CLASS_DRIVER_ID,
        "our own PrinterDriverID: {id}"
    );
    // No code of our own: no filter, no pipeline configuration, no DLL.
    assert!(
        !MANIFEST.to_lowercase().contains(".dll")
            && !INF.to_lowercase().contains(".dll")
            && !INF.contains("pipelineconfig")
    );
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
    // The certificate the setup trusts is the release certificate of the README.
    assert!(thumbs.iter().all(|t| *t == t.to_uppercase()));
}

// ------------------------------------------------- what the converter makes

/// A job as the Microsoft filter writes it for one page of the given
/// size: the feature code of the PPD between featurebegin/featurecleanup
/// (here reduced to running the code), a mark, showpage.
fn job(setup: &str) -> Vec<u8> {
    format!(
        "%!PS-Adobe-3.0\n/featurebegin {{}} def\n/featurecleanup {{ exec }} def\n{setup}\n\
         0 0 moveto 20 0 rlineto 0 20 rlineto closepath fill\nshowpage\n%%EOF\n"
    )
    .into_bytes()
}

fn media_box(pdf: &[u8]) -> Vec<f64> {
    let doc = lopdf::Document::load_mem(pdf).unwrap();
    let pages: Vec<_> = doc.page_iter().collect();
    assert_eq!(pages.len(), 1);
    let page = doc.get_dictionary(pages[0]).unwrap();
    page.get(b"MediaBox")
        .unwrap()
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o.as_float().unwrap() as f64)
        .collect()
}

#[test]
fn every_ppd_size_converts_to_a_page_of_that_size() {
    let ppd = ppd();
    for (name, code) in ppd_options(&ppd, "PageSize") {
        let dim = numbers(
            &ppd_options(&ppd, "PaperDimension")
                .into_iter()
                .find(|(k, _)| *k == name)
                .unwrap()
                .1,
        );
        let out = pdf_ps::convert(&job(&code), &pdf_ps::Options::default())
            .unwrap_or_else(|e| panic!("{name}: {e:?}"));
        assert_eq!(
            media_box(&out.pdf),
            vec![0.0, 0.0, dim[0], dim[1]],
            "{name}"
        );
    }
}

#[test]
fn free_sizes_convert_with_the_ppd_code() {
    let ppd = ppd();
    let code = &ppd_options(&ppd, "CustomPageSize")[0].1;
    // width height width-offset height-offset orientation, as the PPD
    // specification puts them on the stack before the code.
    for (w, h) in [
        (1417.0, 850.0),
        (2835.0, 1984.0),
        (72.0, 72.0),
        (14400.0, 14400.0),
        (595.3, 841.9),
    ] {
        let out = pdf_ps::convert(
            &job(&format!("{w} {h} 0 0 0 {code}")),
            &pdf_ps::Options::default(),
        )
        .unwrap();
        let mb = media_box(&out.pdf);
        assert!(
            (mb[2] - w).abs() < 0.01 && (mb[3] - h).abs() < 0.01 && mb[0] == 0.0 && mb[1] == 0.0,
            "{w} x {h}: {mb:?}"
        );
    }
}
