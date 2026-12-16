//! Checks on the NSIS installer configuration (no installer is built here).

const TAURI_CONF: &str = include_str!("../tauri.conf.json");
const TEMPLATE: &str = include_str!("../nsis/installer.nsi");
const SIGNING_CONF: &str = include_str!("../tauri.signing.conf.json");
const UI_LOCKFILE: &str = include_str!("../../ui/pnpm-lock.yaml");

fn tauri_conf() -> serde_json::Value {
    serde_json::from_str(TAURI_CONF).expect("tauri.conf.json parses")
}

/// The installer registers this version (Apps list, `DisplayVersion`) and
/// compares the next setup against it to decide between update, repair and
/// downgrade, so it must be the version the app itself reports.
#[test]
fn bundle_version_matches_workspace_version() {
    assert_eq!(
        tauri_conf()["version"].as_str(),
        Some(env!("CARGO_PKG_VERSION")),
        "tauri.conf.json \"version\" and the workspace version in Cargo.toml must be bumped together"
    );
}

/// nsis/installer.nsi is a copy of the Tauri CLI's NSIS template with the
/// in-place update changes (#4). A CLI bump must bring the new upstream
/// template along, otherwise the installer silently keeps the old one.
#[test]
fn nsis_template_matches_tauri_cli_version() {
    let template_version = TEMPLATE
        .lines()
        .find_map(|l| l.strip_prefix("; Copy of the Tauri NSIS template of tauri-cli v"))
        .map(str::trim)
        .expect("installer.nsi names the tauri-cli version it is based on");

    let mut lines = UI_LOCKFILE.lines().map(str::trim);
    lines
        .by_ref()
        .find(|l| *l == "'@tauri-apps/cli':")
        .expect("pnpm-lock.yaml lists @tauri-apps/cli");
    let cli_version = lines
        .find_map(|l| l.strip_prefix("version: "))
        .expect("pnpm-lock.yaml pins the @tauri-apps/cli version");

    assert_eq!(
        template_version, cli_version,
        "@tauri-apps/cli changed: re-apply the \"Docura:\" blocks of nsis/installer.nsi to the new upstream template \
         (crates/tauri-bundler/src/bundle/windows/nsis/installer.nsi) and update its version line"
    );
}

#[test]
fn installer_uses_the_update_template() {
    let nsis = &tauri_conf()["bundle"]["windows"]["nsis"];
    assert_eq!(nsis["template"].as_str(), Some("nsis/installer.nsi"));
    assert_eq!(nsis["installerHooks"].as_str(), Some("nsis/hooks.nsi"));
    // The in-place update: detected in .onInit, no "uninstall first" page.
    assert!(TEMPLATE.contains("StrCpy $UpdateMode 1"));
    assert!(TEMPLATE.contains("${IfThen} $UpdateMode = 1 ${|} Abort ${|}"));
}

/// Plain builds (development, CI, other machines) stay unsigned: signing is
/// only switched on by `--config src-tauri/tauri.signing.conf.json`, which
/// `just build` adds when DOCURA_SIGN_THUMBPRINT is set.
#[test]
fn default_build_is_unsigned() {
    let windows = &tauri_conf()["bundle"]["windows"];
    for key in ["signCommand", "certificateThumbprint"] {
        assert!(
            windows.get(key).is_none(),
            "tauri.conf.json must not set bundle.windows.{key}; signing belongs in tauri.signing.conf.json"
        );
    }
}

/// Release signing goes through scripts/sign-windows.ps1, which signs only
/// Docura's own binaries. Tauri's certificateThumbprint would also sign
/// pdfium.dll and the NSIS plugins.
#[test]
fn signing_config_uses_the_filter_script() {
    let conf: serde_json::Value =
        serde_json::from_str(SIGNING_CONF).expect("tauri.signing.conf.json parses");
    let windows = &conf["bundle"]["windows"];
    assert!(windows.get("certificateThumbprint").is_none());
    let args: Vec<&str> = windows["signCommand"]["args"]
        .as_array()
        .expect("signCommand has args")
        .iter()
        .map(|a| a.as_str().expect("args are strings"))
        .collect();
    assert_eq!(args.last(), Some(&"%1"), "the file to sign comes last");
    // Relative to src-tauri, the Tauri CLI's working directory while bundling.
    let script = args
        .iter()
        .find(|a| a.ends_with("sign-windows.ps1"))
        .expect("signCommand runs scripts/sign-windows.ps1");
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(script);
    assert!(path.is_file(), "{} does not exist", path.display());
}

/// Without "= 0", makensis only logs a failed uninstaller signing and packs
/// the unsigned uninstaller into a signed setup.
#[test]
fn failed_uninstaller_signing_stops_the_build() {
    assert!(TEMPLATE.contains("!uninstfinalize '${UNINSTALLERSIGNCOMMAND}' = 0"));
}

/// Our own installer texts exist in English and German (#63), every one the
/// template and the hooks use is defined, and the hooks file carries a
/// UTF-8 BOM (without it NSIS reads it in the ANSI code page and the
/// umlauts break).
#[test]
fn installer_texts_are_english_and_german() {
    let hooks_bytes = include_bytes!("../nsis/hooks.nsi");
    assert!(hooks_bytes.starts_with(&[0xEF, 0xBB, 0xBF]), "hooks.nsi needs a UTF-8 BOM");
    let hooks = std::str::from_utf8(hooks_bytes).unwrap();
    let nsis = &tauri_conf()["bundle"]["windows"]["nsis"];
    assert_eq!(nsis["languages"], serde_json::json!(["English", "German"]));
    assert_eq!(nsis["displayLanguageSelector"], serde_json::json!(false), "the language of Windows decides");
    assert!(TEMPLATE.contains("!insertmacro DocuraLangStrings"));
    let mut defined: std::collections::BTreeMap<String, Vec<String>> = Default::default();
    for l in hooks.lines().map(str::trim).filter(|l| l.starts_with("LangString Docura")) {
        let mut it = l.split_whitespace();
        let (_, name, lang) = (it.next(), it.next().unwrap(), it.next().unwrap());
        defined.entry(name.to_string()).or_default().push(lang.to_string());
    }
    assert!(defined.len() >= 8, "{defined:?}");
    for (name, langs) in &defined {
        assert_eq!(langs, &["${LANG_ENGLISH}", "${LANG_GERMAN}"], "{name}");
    }
    let used: std::collections::BTreeSet<String> = [TEMPLATE, hooks]
        .iter()
        .flat_map(|t| t.split("$(Docura").skip(1).map(|s| format!("Docura{}", s.split(')').next().unwrap())))
        .collect();
    for u in &used {
        assert!(defined.contains_key(u), "{u} is used but not defined");
    }
    // No English sentence of ours left in a message box.
    for l in [TEMPLATE, hooks].iter().flat_map(|t| t.lines()).filter(|l| l.contains("MessageBox")) {
        assert!(l.contains("$(Docura") || l.contains("$(") , "message box without a language string: {l}");
    }
}
