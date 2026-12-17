//! The Acrobat forms API of the engine: formats, validation, calculations,
//! and that a script cannot get out or run for ever.

use pdf_formjs::{commit, Field, Form, Scripts};

fn text(value: &str) -> Field {
    Field { value: value.into(), kind: "text".into(), ..Field::default() }
}

fn with(value: &str, set: impl FnOnce(&mut Scripts)) -> Field {
    let mut f = text(value);
    set(&mut f.scripts);
    f
}

fn form(fields: Vec<(&str, Field)>, order: &[&str]) -> Form {
    Form { fields: fields.into_iter().map(|(n, f)| (n.to_string(), f)).collect(), order: order.iter().map(|s| s.to_string()).collect() }
}

/// What a field with `format` shows for `value`.
fn shown(format: &str, value: &str) -> String {
    let f = form(vec![("f", with("", |s| s.format = format.into()))], &[]);
    let out = commit(&f, Some(("f", value))).unwrap();
    assert!(!out.rejected, "{format} refused {value}: {}", out.message);
    out.display.get("f").cloned().unwrap_or_default()
}

#[test]
fn number_formats() {
    let cases = [
        ("AFNumber_Format(2, 0, 0, 0, \"\", true);", "1234567.891", "1,234,567.89"),
        ("AFNumber_Format(2, 1, 0, 0, \"\", true);", "1234567.891", "1234567.89"),
        ("AFNumber_Format(2, 2, 0, 0, \"\", true);", "1234567.891", "1.234.567,89"),
        ("AFNumber_Format(2, 3, 0, 0, \"\", true);", "1234.5", "1234,50"),
        ("AFNumber_Format(0, 4, 0, 0, \"\", true);", "1234567", "1'234'567"),
        ("AFNumber_Format(2, 2, 0, 0, \" €\", false);", "12.5", "12,50 €"),
        ("AFNumber_Format(2, 0, 0, 0, \"$\", true);", "-3", "-$3.00"),
        ("AFNumber_Format(2, 0, 2, 0, \"\", true);", "-3", "(3.00)"),
        ("AFNumber_Format(1, 0, 0, 0, \"\", true);", "-0.01", "0.0"),
        ("AFNumber_Format(2, 0, 0, 0, \"\", true);", "", ""),
        ("AFPercent_Format(1, 2);", "0.195", "19,5%"),
        ("AFPercent_Format(0, 0);", "-0.5", "-50%"),
        ("AFSpecial_Format(0);", "12345", "12345"),
        ("AFSpecial_Format(1);", "123456789", "12345-6789"),
        ("AFSpecial_Format(2);", "5551234567", "(555) 123-4567"),
        ("AFSpecial_Format(3);", "123456789", "123-45-6789"),
    ];
    for (format, value, want) in cases {
        assert_eq!(shown(format, value), want, "{format} on {value:?}");
    }
}

#[test]
fn date_and_time_formats() {
    let cases = [
        ("AFDate_FormatEx(\"dd.mm.yyyy\");", "24.12.2026", "24.12.2026"),
        ("AFDate_FormatEx(\"dd.mm.yyyy\");", "1.2.26", "01.02.2026"),
        ("AFDate_FormatEx(\"dd.mm.yyyy\");", "24122026", "24.12.2026"),
        ("AFDate_FormatEx(\"yyyy-mm-dd\");", "2026-2-9", "2026-02-09"),
        ("AFDate_FormatEx(\"d. mmmm yyyy\");", "3. März 2026", "3. March 2026"),
        ("AFDate_FormatEx(\"mmm d, yyyy\");", "Dec 24, 2026", "Dec 24, 2026"),
        ("AFDate_FormatEx(\"dddd, d.m.yy\");", "24.12.26", "Thursday, 24.12.26"),
        ("AFDate_Format(2);", "3/7/99", "03/07/99"),
        ("AFTime_Format(0);", "7:05", "07:05"),
        ("AFTime_Format(1);", "19:30", "7:30 pm"),
        ("AFTime_FormatEx(\"HH:MM:ss\");", "7:05:09", "07:05:09"),
    ];
    for (format, value, want) in cases {
        assert_eq!(shown(format, value), want, "{format} on {value:?}");
    }
}

#[test]
fn keystroke_and_validate_scripts_refuse_a_value() {
    let refused = |set: &dyn Fn(&mut Scripts), value: &str| {
        let f = form(vec![("f", with("old", set))], &[]);
        let out = commit(&f, Some(("f", value))).unwrap();
        (out.rejected, out.message, out.values.get("f").cloned())
    };
    let range = |s: &mut Scripts| s.validate = "AFRange_Validate(true, 1, true, 10);".into();
    assert_eq!(refused(&range, "5"), (false, String::new(), Some("5".into())));
    assert_eq!(refused(&range, ""), (false, String::new(), Some(String::new())));
    let (rejected, message, value) = refused(&range, "11");
    assert!(rejected && message.contains("less than or equal to 10") && value.is_none(), "{message}");
    assert!(refused(&range, "abc").0);

    // A date that does not exist.
    let date = |s: &mut Scripts| s.keystroke = "AFDate_KeystrokeEx(\"dd.mm.yyyy\");".into();
    assert!(!refused(&date, "28.02.2027").0);
    assert!(refused(&date, "30.02.2027").0);
    assert!(refused(&date, "morgen").0);

    // A number typed with a decimal comma is stored with a point.
    let number = |s: &mut Scripts| s.keystroke = "AFNumber_Keystroke(2, 2, 0, 0, \"\", true);".into();
    assert_eq!(refused(&number, "1.234,5").2.as_deref(), Some("1234.5"));
    assert!(refused(&number, "12a").0);

    let mask = |s: &mut Scripts| s.keystroke = "AFSpecial_KeystrokeEx(\"AA-999\");".into();
    assert!(!refused(&mask, "DE-123").0);
    assert!(refused(&mask, "D1-123").0);

    // A script of its own with its own message.
    let own = |s: &mut Scripts| s.validate = "if (event.value.length < 3) { app.alert(\"Mindestens drei Zeichen\"); event.rc = false; }".into();
    assert_eq!(refused(&own, "ab").1, "Mindestens drei Zeichen");
    assert!(!refused(&own, "abc").0);
}

#[test]
fn calculations_run_in_the_order_of_the_form() {
    let calc = |script: &str| with("", |s| s.calculate = script.into());
    let mut f = form(
        vec![
            ("menge", text("3")),
            ("preis", text("19.99")),
            ("netto", calc("/** BVCALC menge * preis EVCALC **/\nevent.value = AFMakeNumber(getField(\"menge\").value) * AFMakeNumber(getField(\"preis\").value);")),
            ("mwst", calc("event.value = this.getField(\"netto\").value * 0.19;")),
            ("brutto", with("", |s| {
                s.calculate = "AFSimple_Calculate(\"SUM\", new Array(\"netto\", \"mwst\"));".into();
                s.format = "AFNumber_Format(2, 2, 0, 0, \" €\", false);".into();
            })),
        ],
        &["netto", "mwst", "brutto"],
    );
    let out = commit(&f, Some(("menge", "4"))).unwrap();
    assert_eq!(out.values.get("menge").map(String::as_str), Some("4"));
    assert_eq!(out.values.get("netto").map(String::as_str), Some("79.96"));
    assert_eq!(out.values.get("mwst").map(String::as_str), Some("15.1924"));
    assert_eq!(out.values.get("brutto").map(String::as_str), Some("95.1524"));
    assert_eq!(out.display.get("brutto").map(String::as_str), Some("95,15 €"));
    assert!(out.log.is_empty(), "{:?}", out.log);

    // In the wrong order a result lags one step behind, as in Acrobat.
    f.order = vec!["brutto".into(), "mwst".into(), "netto".into()];
    let out = commit(&f, Some(("menge", "4"))).unwrap();
    assert_eq!(out.values.get("brutto").map(String::as_str), Some("0"));

    // Without a changed field everything is calculated and formatted.
    f.order = vec!["netto".into(), "mwst".into(), "brutto".into()];
    let out = commit(&f, None).unwrap();
    assert_eq!(out.values.get("netto").map(String::as_str), Some("59.97"));
    assert_eq!(out.display.get("brutto").map(String::as_str), Some("71,36 €"));
}

#[test]
fn simple_calculations() {
    for (function, want) in [("SUM", "6.5"), ("PRD", "0"), ("AVG", "1.625"), ("MIN", "0"), ("MAX", "4")] {
        let script = format!("AFSimple_Calculate(\"{function}\", new Array(\"a\", \"b\", \"c\", \"leer\"));");
        let f = form(vec![("a", text("1")), ("b", text("1,5")), ("c", text("4")), ("leer", text("")), ("r", with("x", |s| s.calculate = script.clone()))], &["r"]);
        let out = commit(&f, None).unwrap();
        assert_eq!(out.values.get("r").map(String::as_str), Some(want), "{function}");
    }
    // A parent name stands for all its children; a ticked box counts with its value.
    let mut boxed = text("5");
    boxed.kind = "checkbox".into();
    let f = form(
        vec![("pos.a", text("2")), ("pos.b", text("3")), ("extra", boxed), ("r", with("", |s| s.calculate = "AFSimple_Calculate(\"SUM\", \"pos, extra\");".into()))],
        &["r"],
    );
    assert_eq!(commit(&f, None).unwrap().values.get("r").map(String::as_str), Some("10"));
}

#[test]
fn a_script_cannot_get_out_and_cannot_run_for_ever() {
    let probe = "event.value = [typeof require, typeof process, typeof fetch, typeof XMLHttpRequest, typeof Deno, typeof importScripts, typeof window, typeof globalThis.__TAURI__].join(\",\");";
    let f = form(vec![("r", with("", |s| s.calculate = probe.into()))], &["r"]);
    let out = commit(&f, None).unwrap();
    assert_eq!(out.values.get("r").map(String::as_str), Some("undefined,undefined,undefined,undefined,undefined,undefined,undefined,undefined"));

    // An endless loop and endless recursion end as script errors; the form goes on.
    let f = form(
        vec![
            ("loop", with("", |s| s.calculate = "while (true) {}".into())),
            ("deep", with("", |s| s.calculate = "function f() { return f(); } f();".into())),
            ("bad", with("", |s| s.calculate = "this is not javascript".into())),
            ("ok", with("", |s| s.calculate = "event.value = 1 + 1;".into())),
        ],
        &["loop", "deep", "bad", "ok"],
    );
    let t = std::time::Instant::now();
    let out = commit(&f, None);
    assert!(t.elapsed() < std::time::Duration::from_secs(20), "took {:?}", t.elapsed());
    match out {
        // The limit is an error the script cannot catch: the run ends.
        Err(e) => assert!(e.to_string().contains("form script engine"), "{e}"),
        Ok(out) => {
            assert_eq!(out.values.get("ok").map(String::as_str), Some("2"));
            assert!(out.log.len() >= 3, "{:?}", out.log);
        }
    }
}

#[test]
fn util_and_the_field_object() {
    let script = "var f = this.getField(\"a\"); event.value = [typeof f.value, f.value + 1, typeof this.getField(\"t\").value, this.getField(\"nix\"), util.printf(\"%.2f|%d|%s|%,2.1f\", 3.14159, 42.9, \"x\", 1234.56), util.printd(\"yyyy-mm-dd\", util.scand(\"dd.mm.yyyy\", \"05.03.2026\"))].join(\";\");";
    let f = form(vec![("a", text("41")), ("t", text("abc")), ("r", with("", |s| s.calculate = script.into()))], &["r"]);
    let out = commit(&f, None).unwrap();
    assert!(out.log.is_empty(), "{:?}", out.log);
    assert_eq!(out.values.get("r").map(String::as_str), Some("number;42;string;;3.14|42|x|1.234,6;2026-03-05"));
}
