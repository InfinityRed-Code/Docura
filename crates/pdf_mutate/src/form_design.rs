//! The form designer's writes: create an AcroForm field, change it, remove
//! it, and report every field the way the designer shows it
//! ([`pdf_types::FieldDesign`]).
//!
//! A field is written complete, so that it works in any viewer without
//! /NeedAppearances: entry in /AcroForm /Fields (parents for a name with
//! dots), widget annotation on its page, flags, default appearance with
//! its font in /DR, and an appearance stream. Text, choice and push button
//! appearances come from `form_ap`; check boxes, radio buttons and
//! signature fields are drawn here.
//!
//! A widget is addressed by its page and its position in the page's
//! /Annots, like `FormFieldInfo::annot_index`.

use std::collections::HashMap;

use lopdf::{dictionary, Dictionary, Document, Object, ObjectId, Stream};
use pdf_types::{CheckStyle, FieldActionKind, FieldBorderStyle, FieldDesign, FieldOption, FieldVisibility, FormFieldKind, RectPt};

use crate::annotations::{append_annot_to_page, ensure_std_font, page_id_for, page_view, pdf_string_utf16be, rect_native, std_font};
use crate::{MutateError, MutateResult};

/// Bound for walks along /Parent and into /Kids.
const MAX_DEPTH: usize = 64;

// Field flags (/Ff, PDF 32000-1 tables 221, 226, 228, 230).
const FF_READONLY: u32 = 1;
const FF_REQUIRED: u32 = 1 << 1;
const FF_NO_EXPORT: u32 = 1 << 2;
const FF_MULTILINE: u32 = 1 << 12;
const FF_PASSWORD: u32 = 1 << 13;
const FF_NO_TOGGLE_TO_OFF: u32 = 1 << 14;
const FF_RADIO: u32 = 1 << 15;
const FF_PUSHBUTTON: u32 = 1 << 16;
const FF_COMBO: u32 = 1 << 17;
const FF_EDIT: u32 = 1 << 18;
const FF_SORT: u32 = 1 << 19;
const FF_MULTI_SELECT: u32 = 1 << 21;
const FF_NO_SCROLL: u32 = 1 << 23;
const FF_COMB: u32 = 1 << 24;
const FF_COMMIT_ON_CHANGE: u32 = 1 << 26;

// Annotation flags (/F).
const F_HIDDEN: i64 = 1 << 1;
const F_PRINT: i64 = 1 << 2;
const F_NO_VIEW: i64 = 1 << 5;

fn bad(msg: impl Into<String>) -> MutateError {
    MutateError::Parse(msg.into())
}

fn deref<'a>(doc: &'a Document, o: &'a Object) -> &'a Object {
    match o {
        Object::Reference(r) => doc.get_object(*r).unwrap_or(o),
        other => other,
    }
}

fn get<'a>(doc: &'a Document, d: &'a Dictionary, key: &[u8]) -> Option<&'a Object> {
    d.get(key).ok().map(|o| deref(doc, o))
}

fn number(o: &Object) -> Option<f32> {
    match o {
        Object::Integer(i) => Some(*i as f32),
        Object::Real(r) => Some(*r),
        _ => None,
    }
}

fn text(o: &Object) -> Option<String> {
    o.as_str().ok().map(crate::read::decode_pdf_string)
}

/// A text string: plain where it is ASCII, UTF-16BE otherwise.
fn text_obj(s: &str) -> Object {
    if s.is_ascii() {
        Object::string_literal(s)
    } else {
        pdf_string_utf16be(s)
    }
}

fn name_of(o: &Object) -> Option<String> {
    o.as_name().ok().map(|n| String::from_utf8_lossy(n).into_owned())
}

/// The catalog's /AcroForm as an indirect dictionary with a /Fields array
/// of its own, created or promoted from an inline one where needed.
fn ensure_acroform(doc: &mut Document) -> MutateResult<ObjectId> {
    let root = doc.trailer.get(b"Root").and_then(|o| o.as_reference()).map_err(|e| bad(e.to_string()))?;
    let entry = doc.get_dictionary(root).map_err(|e| bad(e.to_string()))?.get(b"AcroForm").ok().cloned();
    let id = match entry {
        Some(Object::Reference(r)) if doc.get_dictionary(r).is_ok() => r,
        other => {
            let af = match other {
                Some(Object::Dictionary(d)) => d,
                _ => Dictionary::new(),
            };
            let id = doc.add_object(Object::Dictionary(af));
            doc.get_dictionary_mut(root).map_err(|e| bad(e.to_string()))?.set("AcroForm", Object::Reference(id));
            id
        }
    };
    // /Fields inline in the form dictionary: one place to edit.
    let fields = match doc.get_dictionary(id).ok().and_then(|d| d.get(b"Fields").ok().cloned()) {
        Some(Object::Array(a)) => a,
        Some(Object::Reference(r)) => doc.get_object(r).ok().and_then(|o| o.as_array().ok().cloned()).unwrap_or_default(),
        _ => Vec::new(),
    };
    doc.get_dictionary_mut(id).map_err(|e| bad(e.to_string()))?.set("Fields", Object::Array(fields));
    Ok(id)
}

fn acroform(doc: &Document) -> Option<ObjectId> {
    let root = doc.trailer.get(b"Root").ok()?.as_reference().ok()?;
    doc.get_dictionary(root).ok()?.get(b"AcroForm").ok()?.as_reference().ok()
}

/// The children of a field (`Some`) or the top-level fields (`None`).
fn children(doc: &Document, parent: Option<ObjectId>) -> Vec<ObjectId> {
    let list = match parent {
        Some(p) => doc.get_dictionary(p).ok().and_then(|d| get(doc, d, b"Kids")),
        None => acroform(doc).and_then(|af| doc.get_dictionary(af).ok()).and_then(|d| get(doc, d, b"Fields")),
    };
    match list {
        Some(Object::Array(a)) => a.iter().filter_map(|o| o.as_reference().ok()).collect(),
        _ => Vec::new(),
    }
}

fn set_children(doc: &mut Document, parent: Option<ObjectId>, kids: Vec<ObjectId>) -> MutateResult<()> {
    let array = Object::Array(kids.into_iter().map(Object::Reference).collect());
    match parent {
        Some(p) => doc.get_dictionary_mut(p).map_err(|e| bad(e.to_string()))?.set("Kids", array),
        None => {
            let af = ensure_acroform(doc)?;
            doc.get_dictionary_mut(af).map_err(|e| bad(e.to_string()))?.set("Fields", array);
        }
    }
    Ok(())
}

fn partial_name(doc: &Document, id: ObjectId) -> Option<String> {
    let d = doc.get_dictionary(id).ok()?;
    get(doc, d, b"T").and_then(text)
}

fn parent_of(doc: &Document, id: ObjectId) -> Option<ObjectId> {
    doc.get_dictionary(id).ok()?.get(b"Parent").ok()?.as_reference().ok()
}

/// The field a widget belongs to: itself when it carries a name, else its
/// parent (a radio group, or a field with several widgets).
fn field_of(doc: &Document, widget: ObjectId) -> ObjectId {
    if partial_name(doc, widget).is_some() {
        return widget;
    }
    parent_of(doc, widget).unwrap_or(widget)
}

fn full_name(doc: &Document, field: ObjectId) -> String {
    let mut parts = Vec::new();
    let mut cur = Some(field);
    for _ in 0..MAX_DEPTH {
        let Some(id) = cur else { break };
        if let Some(t) = partial_name(doc, id) {
            parts.push(t);
        }
        cur = parent_of(doc, id).filter(|p| *p != id);
    }
    parts.reverse();
    parts.join(".")
}

/// An attribute of a field, its own or inherited.
fn inherited<'a>(doc: &'a Document, id: ObjectId, key: &[u8]) -> Option<&'a Object> {
    let mut cur = id;
    for _ in 0..MAX_DEPTH {
        let d = doc.get_dictionary(cur).ok()?;
        if let Some(o) = get(doc, d, key) {
            return Some(o);
        }
        cur = parent_of(doc, cur).filter(|p| *p != cur)?;
    }
    None
}

fn find_child(doc: &Document, parent: Option<ObjectId>, t: &str) -> Option<ObjectId> {
    children(doc, parent).into_iter().find(|k| partial_name(doc, *k).as_deref() == Some(t))
}

/// The field with the fully qualified `name`, if there is one.
fn find_field(doc: &Document, name: &str) -> Option<ObjectId> {
    let mut parent = None;
    for part in name.split('.') {
        parent = Some(find_child(doc, parent, part)?);
    }
    parent
}

fn check_name(name: &str) -> MutateResult<()> {
    if name.is_empty() || name.split('.').any(|p| p.trim().is_empty()) {
        return Err(bad("FIELD_NAME_INVALID"));
    }
    Ok(())
}

/// The parent for a field named `name` (creating the fields of the leading
/// parts where they are missing) and the last part of the name.
fn parent_chain(doc: &mut Document, name: &str) -> MutateResult<(Option<ObjectId>, String)> {
    let mut parts: Vec<&str> = name.split('.').collect();
    let last = parts.pop().unwrap_or_default().to_string();
    let mut parent = None;
    for part in parts {
        parent = Some(match find_child(doc, parent, part) {
            // A field with widgets of its own cannot hold other fields.
            Some(id) if doc.get_dictionary(id).is_ok_and(|d| d.has(b"Subtype")) => return Err(bad("FIELD_NAME_IN_USE")),
            Some(id) => id,
            None => {
                let mut d = dictionary! { "T" => text_obj(part), "Kids" => Object::Array(Vec::new()) };
                if let Some(p) = parent {
                    d.set("Parent", Object::Reference(p));
                }
                let id = doc.add_object(d);
                let mut kids = children(doc, parent);
                kids.push(id);
                set_children(doc, parent, kids)?;
                id
            }
        });
    }
    Ok((parent, last))
}

fn kind_of(doc: &Document, field: ObjectId) -> FormFieldKind {
    let flags = inherited(doc, field, b"Ff").and_then(number).unwrap_or(0.0) as u32;
    match inherited(doc, field, b"FT").and_then(|o| o.as_name().ok()) {
        Some(b"Tx") => FormFieldKind::Text,
        Some(b"Ch") if flags & FF_COMBO != 0 => FormFieldKind::ComboBox,
        Some(b"Ch") => FormFieldKind::ListBox,
        Some(b"Btn") if flags & FF_PUSHBUTTON != 0 => FormFieldKind::PushButton,
        Some(b"Btn") if flags & FF_RADIO != 0 => FormFieldKind::Radio,
        Some(b"Btn") => FormFieldKind::Checkbox,
        Some(b"Sig") => FormFieldKind::Signature,
        _ => FormFieldKind::Unknown,
    }
}

fn field_flags(d: &FieldDesign) -> u32 {
    let mut f = 0;
    let mut set = |on: bool, bit: u32| {
        if on {
            f |= bit;
        }
    };
    set(d.readonly, FF_READONLY);
    set(d.required, FF_REQUIRED);
    set(d.no_export, FF_NO_EXPORT);
    match d.kind {
        FormFieldKind::Text => {
            set(d.multiline, FF_MULTILINE);
            set(d.password, FF_PASSWORD);
            set(d.no_scroll, FF_NO_SCROLL);
            set(d.comb && d.max_len > 0 && !d.multiline && !d.password, FF_COMB);
        }
        FormFieldKind::ComboBox | FormFieldKind::ListBox => {
            set(d.kind == FormFieldKind::ComboBox, FF_COMBO);
            set(d.editable && d.kind == FormFieldKind::ComboBox, FF_EDIT);
            set(d.sorted, FF_SORT);
            set(d.multi_select && d.kind == FormFieldKind::ListBox, FF_MULTI_SELECT);
            set(d.commit_on_change, FF_COMMIT_ON_CHANGE);
        }
        FormFieldKind::Radio => set(true, FF_RADIO | FF_NO_TOGGLE_TO_OFF),
        FormFieldKind::PushButton => set(true, FF_PUSHBUTTON),
        _ => {}
    }
    f
}

fn annot_flags(v: FieldVisibility) -> i64 {
    match v {
        FieldVisibility::Visible => F_PRINT,
        FieldVisibility::Hidden => F_HIDDEN,
        FieldVisibility::NoPrint => 0,
        FieldVisibility::PrintOnly => F_PRINT | F_NO_VIEW,
    }
}

fn visibility(flags: i64) -> FieldVisibility {
    if flags & F_HIDDEN != 0 {
        FieldVisibility::Hidden
    } else if flags & F_NO_VIEW != 0 {
        FieldVisibility::PrintOnly
    } else if flags & F_PRINT == 0 {
        FieldVisibility::NoPrint
    } else {
        FieldVisibility::Visible
    }
}

fn color(c: [f32; 3]) -> Object {
    Object::Array(c.iter().map(|v| Object::Real(v.clamp(0.0, 1.0))).collect())
}

fn read_color(doc: &Document, o: Option<&Object>) -> Option<[f32; 3]> {
    let Object::Array(a) = o? else { return None };
    let n: Vec<f32> = a.iter().filter_map(|v| number(deref(doc, v))).collect();
    match n.len() {
        1 => Some([n[0]; 3]),
        3 => Some([n[0], n[1], n[2]]),
        // CMYK, close enough for a colour swatch.
        4 => Some([(1.0 - n[0]) * (1.0 - n[3]), (1.0 - n[1]) * (1.0 - n[3]), (1.0 - n[2]) * (1.0 - n[3])]),
        _ => None,
    }
}

fn num(v: f32) -> String {
    let s = format!("{v:.3}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// The name of the appearance state of a check box or radio button that
/// is on. Empty and "Off" are not usable.
fn on_state(d: &FieldDesign, fallback: &str) -> String {
    let v = d.export_value.trim();
    if v.is_empty() || v == "Off" { fallback.to_string() } else { v.to_string() }
}

/// What the widget itself carries: place, visibility, look.
fn apply_widget(doc: &mut Document, widget: ObjectId, d: &FieldDesign, rect: Option<(f32, f32, f32, f32)>) -> MutateResult<()> {
    apply_behaviour(doc, widget, d)?;
    let text_kind = matches!(d.kind, FormFieldKind::Text | FormFieldKind::ComboBox | FormFieldKind::ListBox | FormFieldKind::PushButton);
    let da = if text_kind {
        let (key, base) = std_font(&d.font_family, d.bold, d.italic);
        ensure_std_font(doc, key, base)?;
        let [r, g, b] = d.text_color.map(|v| v.clamp(0.0, 1.0));
        Some(format!("/{key} {} Tf {} {} {} rg", num(d.font_size.max(0.0)), num(r), num(g), num(b)))
    } else {
        None
    };
    let w = doc.get_dictionary_mut(widget).map_err(|e| bad(e.to_string()))?;
    w.set("Type", "Annot");
    w.set("Subtype", "Widget");
    if let Some((llx, lly, urx, ury)) = rect {
        w.set("Rect", vec![Object::Real(llx), Object::Real(lly), Object::Real(urx), Object::Real(ury)]);
    }
    w.set("F", annot_flags(d.visibility));
    let mut mk = match w.get(b"MK") {
        Ok(Object::Dictionary(m)) => m.clone(),
        _ => Dictionary::new(),
    };
    match d.border_color {
        Some(c) if d.border_width > 0.0 => mk.set("BC", color(c)),
        _ => {
            mk.remove(b"BC");
        }
    }
    match d.fill_color {
        Some(c) => mk.set("BG", color(c)),
        None => {
            mk.remove(b"BG");
        }
    }
    if !d.turns.is_multiple_of(4) {
        mk.set("R", (d.turns % 4) as i64 * 90);
    } else {
        mk.remove(b"R");
    }
    match d.kind {
        FormFieldKind::PushButton => mk.set("CA", text_obj(&d.caption)),
        // The mark as the ZapfDingbats character other programs use for it.
        FormFieldKind::Checkbox | FormFieldKind::Radio => mk.set("CA", Object::string_literal(mark_code(d.check_style))),
        _ => {}
    }
    w.set("MK", mk);
    let style = match d.border_style {
        FieldBorderStyle::Solid => "S",
        FieldBorderStyle::Dashed => "D",
        FieldBorderStyle::Beveled => "B",
        FieldBorderStyle::Inset => "I",
        FieldBorderStyle::Underline => "U",
    };
    let mut bs = dictionary! { "W" => Object::Real(d.border_width.max(0.0)), "S" => style };
    if d.border_style == FieldBorderStyle::Dashed {
        bs.set("D", vec![Object::Integer(3)]);
    }
    w.set("BS", bs);
    match da {
        Some(da) => {
            w.set("DA", Object::string_literal(da));
            w.set("Q", d.align.min(2) as i64);
        }
        None => {
            w.remove(b"DA");
            w.remove(b"Q");
        }
    }
    Ok(())
}

/// The action of a widget (/A) as the designer knows it; `None` in the
/// first place when it is of a kind the designer does not offer (it is
/// then left alone).
struct ReadAction {
    known: bool,
    kind: FieldActionKind,
    fields: Vec<String>,
    page: u32,
    uri: String,
    script: String,
}

fn read_action(doc: &Document, w: &Dictionary) -> ReadAction {
    let mut out = ReadAction { known: true, kind: FieldActionKind::None, fields: Vec::new(), page: 0, uri: String::new(), script: String::new() };
    let Some(action) = get(doc, w, b"A") else { return out };
    let Object::Dictionary(a) = action else {
        out.known = false;
        return out;
    };
    // A chain of actions is more than the designer shows.
    let chained = a.has(b"Next");
    match get(doc, a, b"S").and_then(name_of).as_deref() {
        Some("ResetForm") if !chained && get(doc, a, b"Flags").and_then(number).unwrap_or(0.0) as i64 & 1 == 0 => {
            out.kind = FieldActionKind::Reset;
            if let Some(Object::Array(list)) = get(doc, a, b"Fields") {
                for o in list {
                    match deref(doc, o) {
                        Object::Reference(_) => {}
                        Object::Dictionary(_) => {
                            if let Ok(id) = o.as_reference() {
                                out.fields.push(full_name(doc, id));
                            }
                        }
                        other => out.fields.extend(text(other)),
                    }
                }
            }
        }
        Some("GoTo") if !chained => {
            let page = match get(doc, a, b"D") {
                Some(Object::Array(d)) => d.first().and_then(|p| p.as_reference().ok()),
                _ => None,
            };
            match page.and_then(|id| doc.get_pages().into_iter().find(|(_, p)| *p == id)) {
                Some((n, _)) => {
                    out.kind = FieldActionKind::GoToPage;
                    out.page = n.saturating_sub(1);
                }
                None => out.known = false,
            }
        }
        Some("URI") if !chained => {
            out.kind = FieldActionKind::Uri;
            out.uri = get(doc, a, b"URI").and_then(text).unwrap_or_default();
        }
        Some("Named") if !chained => match get(doc, a, b"N").and_then(name_of).as_deref() {
            Some("Print") => out.kind = FieldActionKind::Print,
            Some("FirstPage") => out.kind = FieldActionKind::FirstPage,
            Some("PrevPage") => out.kind = FieldActionKind::PrevPage,
            Some("NextPage") => out.kind = FieldActionKind::NextPage,
            Some("LastPage") => out.kind = FieldActionKind::LastPage,
            _ => out.known = false,
        },
        Some("JavaScript") if !chained => {
            out.kind = FieldActionKind::Script;
            out.script = script_of(doc, action);
        }
        _ => out.known = false,
    }
    out
}

/// Writes the action and the tab entries of `d` on the widget.
fn apply_behaviour(doc: &mut Document, widget: ObjectId, d: &FieldDesign) -> MutateResult<()> {
    let old = read_action(doc, doc.get_dictionary(widget).map_err(|e| bad(e.to_string()))?);
    let named = |n: &str| dictionary! { "S" => "Named", "N" => Object::Name(n.as_bytes().to_vec()) };
    let action = match d.action {
        FieldActionKind::None => None,
        FieldActionKind::Reset => {
            let mut a = dictionary! { "S" => "ResetForm" };
            if !d.action_fields.is_empty() {
                a.set("Fields", d.action_fields.iter().map(|n| text_obj(n)).collect::<Vec<_>>());
            }
            Some(a)
        }
        FieldActionKind::GoToPage => {
            let page = page_id_for(doc, d.action_page).map_err(|_| bad("ACTION_PAGE_INVALID"))?;
            Some(dictionary! { "S" => "GoTo", "D" => vec![Object::Reference(page), Object::Name(b"Fit".to_vec())] })
        }
        FieldActionKind::Uri => {
            let uri = d.action_uri.trim();
            if uri.is_empty() || !uri.is_ascii() {
                return Err(bad("ACTION_URI_INVALID"));
            }
            Some(dictionary! { "S" => "URI", "URI" => Object::string_literal(uri) })
        }
        FieldActionKind::Print => Some(named("Print")),
        FieldActionKind::FirstPage => Some(named("FirstPage")),
        FieldActionKind::PrevPage => Some(named("PrevPage")),
        FieldActionKind::NextPage => Some(named("NextPage")),
        FieldActionKind::LastPage => Some(named("LastPage")),
        FieldActionKind::Script if d.action_script.trim().is_empty() => None,
        // An unchanged script keeps its action as it is (a stream stays one).
        FieldActionKind::Script if old.kind == FieldActionKind::Script && old.script == d.action_script => {
            doc.get_dictionary(widget).ok().and_then(|w| get(doc, w, b"A")).and_then(|a| a.as_dict().ok()).cloned()
        }
        FieldActionKind::Script => Some(dictionary! { "S" => "JavaScript", "JS" => text_obj(&d.action_script) }),
    };
    let w = doc.get_dictionary_mut(widget).map_err(|e| bad(e.to_string()))?;
    match action {
        Some(a) => w.set("A", a),
        // An action the designer does not know stays.
        None if old.known => {
            w.remove(b"A");
        }
        None => {}
    }
    if d.tab_skip || !d.tab_next.is_empty() {
        let mut tab = Dictionary::new();
        if d.tab_skip {
            tab.set("Skip", true);
        }
        if !d.tab_next.is_empty() {
            tab.set("Next", text_obj(&d.tab_next));
            if !d.tab_next_op.is_empty() {
                tab.set("Op", text_obj(&d.tab_next_op));
                tab.set("Value", text_obj(&d.tab_next_value));
            }
        }
        w.set(TAB_KEY, tab);
    } else {
        w.remove(TAB_KEY.as_bytes());
    }
    Ok(())
}

/// Widget entry of Docura's own for what PDF has no place for: a field
/// Tab passes by, and where Tab goes from a field.
const TAB_KEY: &str = "DocuraTab";

/// The JavaScript of an action dictionary: /JS as a string or a stream.
fn script_of(doc: &Document, action: &Object) -> String {
    let Object::Dictionary(a) = deref(doc, action) else { return String::new() };
    match get(doc, a, b"JS") {
        Some(Object::Stream(s)) => {
            let bytes = s.decompressed_content().unwrap_or_else(|_| s.content.clone());
            crate::read::decode_pdf_string(&bytes)
        }
        Some(o) => text(o).unwrap_or_default(),
        None => String::new(),
    }
}

/// The additional actions of a field, resolved.
fn field_actions(doc: &Document, field: ObjectId) -> Option<&Dictionary> {
    match get(doc, doc.get_dictionary(field).ok()?, b"AA")? {
        Object::Dictionary(d) => Some(d),
        _ => None,
    }
}

/// The form's order of calculations (/AcroForm /CO).
fn calc_fields(doc: &Document) -> Vec<ObjectId> {
    let Some(af) = acroform(doc).and_then(|id| doc.get_dictionary(id).ok()) else { return Vec::new() };
    match get(doc, af, b"CO") {
        Some(Object::Array(a)) => a.iter().filter_map(|o| o.as_reference().ok()).collect(),
        _ => Vec::new(),
    }
}

/// Writes the scripts of `d` into the field's /AA (other actions stay) and
/// keeps /CO in step: a field with a calculation is in it, one without is
/// not.
fn apply_scripts(doc: &mut Document, field: ObjectId, d: &FieldDesign) -> MutateResult<()> {
    let mut aa = field_actions(doc, field).cloned().unwrap_or_default();
    for (key, script) in [("K", &d.keystroke_script), ("F", &d.format_script), ("V", &d.validate_script), ("C", &d.calculate_script)] {
        // Unchanged scripts keep their action as it is (a stream stays one).
        if aa.get(key.as_bytes()).is_ok_and(|a| script_of(doc, a) == *script) && !script.is_empty() {
            continue;
        }
        if script.trim().is_empty() {
            aa.remove(key.as_bytes());
        } else {
            aa.set(key, dictionary! { "S" => "JavaScript", "JS" => text_obj(script) });
        }
    }
    let f = doc.get_dictionary_mut(field).map_err(|e| bad(e.to_string()))?;
    if aa.is_empty() {
        f.remove(b"AA");
    } else {
        f.set("AA", aa);
    }
    let calculated = !d.calculate_script.trim().is_empty();
    let mut order = calc_fields(doc);
    let listed = order.contains(&field);
    if calculated != listed {
        if calculated {
            order.push(field);
        } else {
            order.retain(|f| *f != field);
        }
        let af = ensure_acroform(doc)?;
        let afd = doc.get_dictionary_mut(af).map_err(|e| bad(e.to_string()))?;
        if order.is_empty() {
            afd.remove(b"CO");
        } else {
            afd.set("CO", order.into_iter().map(Object::Reference).collect::<Vec<_>>());
        }
        rules_last(doc);
    }
    Ok(())
}

/// Name of the hidden text field that carries the form's rules (show,
/// hide, lock ... depending on other fields) as its calculation script.
/// A calculation of a text field is what every viewer with form scripts
/// runs after each change, so the rules work there as well.
pub const RULES_FIELD: &str = "docura_rules";

/// Keeps the rules field at the end of /CO: rules see calculated values.
fn rules_last(doc: &mut Document) {
    let Some(rules) = find_field(doc, RULES_FIELD) else { return };
    let mut order = calc_fields(doc);
    if order.last() == Some(&rules) || !order.contains(&rules) {
        return;
    }
    order.retain(|f| *f != rules);
    order.push(rules);
    if let Some(afd) = acroform(doc).and_then(|af| doc.get_dictionary_mut(af).ok()) {
        afd.set("CO", order.into_iter().map(Object::Reference).collect::<Vec<_>>());
    }
}

/// The script of the form's rules; empty without rules.
pub fn rules_script(doc: &Document) -> String {
    find_field(doc, RULES_FIELD)
        .and_then(|f| field_actions(doc, f))
        .and_then(|aa| aa.get(b"C").ok())
        .map(|a| script_of(doc, a))
        .unwrap_or_default()
}

/// Sets the script of the form's rules. The hidden field that carries it
/// is made on the first page when needed and removed with an empty script.
pub fn set_rules_script(doc: &mut Document, script: &str) -> MutateResult<()> {
    let at = designs(doc).into_iter().find(|(_, d)| d.name == RULES_FIELD).map(|(k, _)| k);
    let design = FieldDesign {
        kind: FormFieldKind::Text,
        name: RULES_FIELD.to_string(),
        readonly: true,
        no_export: true,
        visibility: FieldVisibility::Hidden,
        border_color: None,
        fill_color: None,
        calculate_script: script.to_string(),
        ..FieldDesign::default()
    };
    match (at, script.trim().is_empty()) {
        (Some((page, index)), true) => delete_field(doc, page, index),
        (None, true) => Ok(()),
        (Some((page, index)), false) => update_field(doc, page, index, None, &design),
        (None, false) => add_field(doc, 0, &RectPt { x0: 0.0, y0: 0.0, x1: 2.0, y1: 2.0 }, &design),
    }
}

/// Sets what a script changed about a field: locked, required, shown
/// (`display`: 0 visible, 1 hidden, 2 not printed, 3 printed only).
pub fn set_field_state(doc: &mut Document, name: &str, readonly: Option<bool>, required: Option<bool>, display: Option<u8>) -> MutateResult<()> {
    let field = find_field(doc, name).ok_or_else(|| bad("FIELD_NOT_FOUND"))?;
    if readonly.is_some() || required.is_some() {
        let old = inherited(doc, field, b"Ff").and_then(|o| o.as_i64().ok()).unwrap_or(0) as u32;
        let mut flags = old;
        for (bit, on) in [(FF_READONLY, readonly), (FF_REQUIRED, required)] {
            match on {
                Some(true) => flags |= bit,
                Some(false) => flags &= !bit,
                None => {}
            }
        }
        if flags != old {
            doc.get_dictionary_mut(field).map_err(|e| bad(e.to_string()))?.set("Ff", flags as i64);
        }
    }
    if let Some(display) = display {
        let shown = annot_flags(match display {
            1 => FieldVisibility::Hidden,
            2 => FieldVisibility::NoPrint,
            3 => FieldVisibility::PrintOnly,
            _ => FieldVisibility::Visible,
        });
        for w in widgets_of(doc, field) {
            let wd = doc.get_dictionary_mut(w).map_err(|e| bad(e.to_string()))?;
            let old = wd.get(b"F").and_then(|o| o.as_i64()).unwrap_or(0);
            wd.set("F", (old & !(F_HIDDEN | F_PRINT | F_NO_VIEW)) | shown);
        }
    }
    Ok(())
}

/// A field as form scripts see it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ScriptField {
    pub name: String,
    pub kind: FormFieldKind,
    /// Text, the export value of the ticked box, or "Off".
    pub value: String,
    pub default_value: String,
    pub readonly: bool,
    pub required: bool,
    /// 0 visible, 1 hidden, 2 not printed, 3 printed only.
    pub display: u8,
    pub options: Vec<FieldOption>,
    pub format: String,
    pub keystroke: String,
    pub validate: String,
    pub calculate: String,
}

/// Every field of the form for the script engine, and the names of the
/// calculated fields in their order.
pub fn script_form(doc: &Document) -> (Vec<ScriptField>, Vec<String>) {
    let mut keys: Vec<(u32, u32)> = Vec::new();
    let all = designs(doc);
    keys.extend(all.keys().copied());
    keys.sort_unstable();
    let mut fields: Vec<ScriptField> = Vec::new();
    for key in keys {
        let d = &all[&key];
        let boxed = matches!(d.kind, FormFieldKind::Checkbox | FormFieldKind::Radio);
        let on = |checked: bool| if checked { d.export_value.clone() } else { "Off".to_string() };
        if let Some(f) = fields.iter_mut().find(|f| f.name == d.name) {
            // Another widget of the field: a ticked one gives the value.
            if boxed && d.checked {
                f.value = d.export_value.clone();
            }
            if boxed && d.default_checked {
                f.default_value = d.export_value.clone();
            }
            continue;
        }
        fields.push(ScriptField {
            name: d.name.clone(),
            kind: d.kind,
            value: if boxed { on(d.checked) } else { d.value.clone() },
            default_value: if boxed { on(d.default_checked) } else { d.default_value.clone() },
            readonly: d.readonly,
            required: d.required,
            display: match d.visibility {
                FieldVisibility::Visible => 0,
                FieldVisibility::Hidden => 1,
                FieldVisibility::NoPrint => 2,
                FieldVisibility::PrintOnly => 3,
            },
            options: d.options.clone(),
            format: d.format_script.clone(),
            keystroke: d.keystroke_script.clone(),
            validate: d.validate_script.clone(),
            calculate: d.calculate_script.clone(),
        });
    }
    let order = calc_fields(doc).into_iter().map(|f| full_name(doc, f)).collect();
    (fields, order)
}

/// Sets the order of calculations: the calculated fields named in `names`
/// first, in that order; calculated fields not named keep their order
/// behind them.
pub fn set_calc_order(doc: &mut Document, names: &[String]) -> MutateResult<()> {
    let old = calc_fields(doc);
    let mut order: Vec<ObjectId> = Vec::new();
    for n in names {
        let id = find_field(doc, n).ok_or_else(|| bad("FIELD_NOT_FOUND"))?;
        if old.contains(&id) && !order.contains(&id) {
            order.push(id);
        }
    }
    for id in old {
        if !order.contains(&id) {
            order.push(id);
        }
    }
    if order.is_empty() {
        return Ok(());
    }
    let af = ensure_acroform(doc)?;
    doc.get_dictionary_mut(af).map_err(|e| bad(e.to_string()))?.set("CO", order.into_iter().map(Object::Reference).collect::<Vec<_>>());
    rules_last(doc);
    Ok(())
}

/// Draws `shown` in the text field `name` without touching its value: the
/// formatted form of the value (a currency amount, a date).
pub fn show_in_field(doc: &mut Document, name: &str, shown: &str) -> MutateResult<()> {
    let field = find_field(doc, name).ok_or_else(|| bad("FIELD_NOT_FOUND"))?;
    for w in widgets_of(doc, field) {
        // A widget that cannot be drawn keeps what it has.
        let _ = crate::form_ap::write_appearance_showing(doc, w, Some(shown));
    }
    Ok(())
}

/// What the field carries: name part, type, flags, values, options.
fn apply_field(doc: &mut Document, field: ObjectId, d: &FieldDesign, t: &str) -> MutateResult<()> {
    let f = doc.get_dictionary_mut(field).map_err(|e| bad(e.to_string()))?;
    f.set("T", text_obj(t));
    f.set(
        "FT",
        match d.kind {
            FormFieldKind::Text => "Tx",
            FormFieldKind::ComboBox | FormFieldKind::ListBox => "Ch",
            FormFieldKind::Signature => "Sig",
            _ => "Btn",
        },
    );
    f.set("Ff", field_flags(d) as i64);
    if d.tooltip.is_empty() {
        f.remove(b"TU");
    } else {
        f.set("TU", text_obj(&d.tooltip));
    }
    let mut value = |key: &str, v: &str| {
        if v.is_empty() {
            f.remove(key.as_bytes());
        } else {
            f.set(key, text_obj(v));
        }
    };
    match d.kind {
        FormFieldKind::Text => {
            value("V", &d.value);
            value("DV", &d.default_value);
            if d.max_len > 0 {
                f.set("MaxLen", d.max_len as i64);
            } else {
                f.remove(b"MaxLen");
            }
        }
        FormFieldKind::ComboBox | FormFieldKind::ListBox => {
            value("V", &d.value);
            value("DV", &d.default_value);
            let opts: Vec<Object> = d
                .options
                .iter()
                .map(|o| {
                    let label = if o.label.is_empty() { &o.export } else { &o.label };
                    if o.export.is_empty() || o.export == *label {
                        text_obj(label)
                    } else {
                        Object::Array(vec![text_obj(&o.export), text_obj(label)])
                    }
                })
                .collect();
            f.set("Opt", opts);
        }
        _ => {}
    }
    Ok(())
}

/// The ZapfDingbats character that stands for a mark in /MK /CA.
fn mark_code(style: CheckStyle) -> &'static str {
    match style {
        CheckStyle::Check => "4",
        CheckStyle::Cross => "8",
        CheckStyle::Circle => "l",
        CheckStyle::Square => "n",
        CheckStyle::Diamond => "u",
        CheckStyle::Star => "H",
    }
}

fn mark_style(code: &str, radio: bool) -> CheckStyle {
    match code {
        "4" => CheckStyle::Check,
        "8" => CheckStyle::Cross,
        "l" => CheckStyle::Circle,
        "n" => CheckStyle::Square,
        "u" => CheckStyle::Diamond,
        "H" => CheckStyle::Star,
        _ if radio => CheckStyle::Circle,
        _ => CheckStyle::Check,
    }
}

/// Circle around (cx, cy) as four curves.
fn circle(cx: f32, cy: f32, r: f32) -> String {
    let k = 0.552_284_8 * r;
    format!(
        "{} {} m {} {} {} {} {} {} c {} {} {} {} {} {} c {} {} {} {} {} {} c {} {} {} {} {} {} c h ",
        num(cx + r), num(cy),
        num(cx + r), num(cy + k), num(cx + k), num(cy + r), num(cx), num(cy + r),
        num(cx - k), num(cy + r), num(cx - r), num(cy + k), num(cx - r), num(cy),
        num(cx - r), num(cy - k), num(cx - k), num(cy - r), num(cx), num(cy - r),
        num(cx + k), num(cy - r), num(cx + r), num(cy - k), num(cx + r), num(cy),
    )
}

fn rgb(c: [f32; 3], stroke: bool) -> String {
    format!("{} {} {} {} ", num(c[0]), num(c[1]), num(c[2]), if stroke { "RG" } else { "rg" })
}

/// Background, border and (when `on`) the mark of a check box or radio
/// button in a box of `w` × `h`; `round` draws the box as a circle.
fn box_content(d: &FieldDesign, w: f32, h: f32, on: bool, round: bool) -> Vec<u8> {
    let mut s = String::from("q ");
    let bw = if d.border_color.is_some() { d.border_width.max(0.0) } else { 0.0 };
    let (cx, cy, r) = (w / 2.0, h / 2.0, (w.min(h) / 2.0 - bw / 2.0).max(0.1));
    if let Some(c) = d.fill_color {
        s += &rgb(c, false);
        s += &if round { format!("{}f ", circle(cx, cy, r)) } else { format!("0 0 {} {} re f ", num(w), num(h)) };
    }
    if let (Some(c), true) = (d.border_color, bw > 0.0) {
        s += &rgb(c, true);
        s += &format!("{} w ", num(bw));
        if d.border_style == FieldBorderStyle::Dashed {
            s += "[3] 0 d ";
        }
        s += &if round {
            format!("{}S ", circle(cx, cy, r))
        } else if d.border_style == FieldBorderStyle::Underline {
            format!("0 {} m {} {} l S ", num(bw / 2.0), num(w), num(bw / 2.0))
        } else {
            format!("{} {} {} {} re S ", num(bw / 2.0), num(bw / 2.0), num(w - bw), num(h - bw))
        };
        s += "[] 0 d ";
    }
    if on {
        // The mark sits in a square inside the border.
        let side = (w.min(h) - 2.0 * bw) * 0.7;
        let (x0, y0) = (cx - side / 2.0, cy - side / 2.0);
        let p = |x: f32, y: f32| format!("{} {} ", num(x0 + x * side), num(y0 + y * side));
        s += &rgb(d.text_color, false);
        s += &rgb(d.text_color, true);
        match d.check_style {
            CheckStyle::Check => s += &format!("{} w 1 J 1 j {}m {}l {}l S ", num(side * 0.14), p(0.08, 0.5), p(0.38, 0.14), p(0.94, 0.9)),
            CheckStyle::Cross => s += &format!("{} w 1 J {}m {}l S {}m {}l S ", num(side * 0.14), p(0.1, 0.1), p(0.9, 0.9), p(0.1, 0.9), p(0.9, 0.1)),
            CheckStyle::Circle => s += &format!("{}f ", circle(cx, cy, side * 0.36)),
            CheckStyle::Square => s += &format!("{}{} {} re f ", p(0.12, 0.12), num(side * 0.76), num(side * 0.76)),
            CheckStyle::Diamond => s += &format!("{}m {}l {}l {}l h f ", p(0.5, 0.0), p(1.0, 0.5), p(0.5, 1.0), p(0.0, 0.5)),
            CheckStyle::Star => {
                let pts: Vec<String> = (0..10)
                    .map(|i| {
                        let a = std::f32::consts::FRAC_PI_2 + i as f32 * std::f32::consts::PI / 5.0;
                        let rad = if i % 2 == 0 { 0.5 } else { 0.2 };
                        p(0.5 + rad * a.cos(), 0.5 + rad * a.sin())
                    })
                    .collect();
                s += &format!("{}m {}h f ", pts[0], pts[1..].iter().map(|q| format!("{q}l ")).collect::<String>());
            }
        }
    }
    s += "Q";
    s.into_bytes()
}

fn widget_size(doc: &Document, widget: ObjectId) -> (f32, f32) {
    let r: Vec<f32> = doc
        .get_dictionary(widget)
        .ok()
        .and_then(|d| get(doc, d, b"Rect"))
        .and_then(|o| o.as_array().ok())
        .map(|a| a.iter().filter_map(|v| number(deref(doc, v))).collect())
        .unwrap_or_default();
    if r.len() == 4 { ((r[2] - r[0]).abs().max(1.0), (r[3] - r[1]).abs().max(1.0)) } else { (1.0, 1.0) }
}

fn form_xobject(doc: &mut Document, w: f32, h: f32, content: Vec<u8>) -> ObjectId {
    doc.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject",
            "Subtype" => "Form",
            "BBox" => vec![Object::Real(0.0), Object::Real(0.0), Object::Real(w), Object::Real(h)],
            "Resources" => Dictionary::new(),
        },
        content,
    ))
}

/// Appearances of a check box or radio button: off and on, and which one
/// shows.
fn write_box_appearance(doc: &mut Document, widget: ObjectId, d: &FieldDesign, on_name: &str, on: bool) -> MutateResult<()> {
    let (w, h) = widget_size(doc, widget);
    let round = d.kind == FormFieldKind::Radio;
    let off_id = form_xobject(doc, w, h, box_content(d, w, h, false, round));
    let on_id = form_xobject(doc, w, h, box_content(d, w, h, true, round));
    let mut states = Dictionary::new();
    states.set("Off", Object::Reference(off_id));
    states.set(on_name.as_bytes().to_vec(), Object::Reference(on_id));
    let wd = doc.get_dictionary_mut(widget).map_err(|e| bad(e.to_string()))?;
    wd.set("AP", dictionary! { "N" => states.clone(), "D" => states });
    wd.set("AS", Object::Name(if on { on_name.as_bytes().to_vec() } else { b"Off".to_vec() }));
    Ok(())
}

/// Appearance of an empty signature field: its box.
fn write_plain_appearance(doc: &mut Document, widget: ObjectId, d: &FieldDesign) -> MutateResult<()> {
    let (w, h) = widget_size(doc, widget);
    let id = form_xobject(doc, w, h, box_content(d, w, h, false, false));
    doc.get_dictionary_mut(widget).map_err(|e| bad(e.to_string()))?.set("AP", dictionary! { "N" => id });
    Ok(())
}

fn write_text_appearance(doc: &mut Document, widget: ObjectId) {
    if let Err(e) = crate::form_ap::write_appearance(doc, widget) {
        tracing::warn!("form designer: no appearance for widget {widget:?}: {e}");
        if let Ok(d) = doc.get_dictionary_mut(widget) {
            d.remove(b"AP");
        }
        if let Some(af) = acroform(doc) {
            if let Ok(af) = doc.get_dictionary_mut(af) {
                af.set("NeedAppearances", Object::Boolean(true));
            }
        }
    }
}

/// The widgets of a field: itself, or its kids.
fn widgets_of(doc: &Document, field: ObjectId) -> Vec<ObjectId> {
    let is_widget = |id: ObjectId| doc.get_dictionary(id).is_ok_and(|d| d.get(b"Subtype").and_then(|o| o.as_name()).is_ok_and(|n| n == b"Widget"));
    let mut out: Vec<ObjectId> = children(doc, Some(field)).into_iter().filter(|k| is_widget(*k)).collect();
    if is_widget(field) {
        out.insert(0, field);
    }
    out
}

/// The on-state of a radio widget or check box, from its appearances.
fn widget_on_state(doc: &Document, widget: ObjectId) -> Option<String> {
    let d = doc.get_dictionary(widget).ok()?;
    let Object::Dictionary(ap) = get(doc, d, b"AP")? else { return None };
    let Object::Dictionary(n) = get(doc, ap, b"N")? else { return None };
    n.iter().map(|(k, _)| String::from_utf8_lossy(k).into_owned()).find(|k| k != "Off")
}

/// Writes the state of a radio group: its value, and every button showing
/// whether it is the chosen one.
fn set_radio_value(doc: &mut Document, group: ObjectId, chosen: Option<&str>) {
    for w in widgets_of(doc, group) {
        let on = widget_on_state(doc, w);
        let state = match (&on, chosen) {
            (Some(s), Some(c)) if s == c => s.clone(),
            _ => "Off".to_string(),
        };
        if let Ok(d) = doc.get_dictionary_mut(w) {
            d.set("AS", Object::Name(state.into_bytes()));
        }
    }
    if let Ok(g) = doc.get_dictionary_mut(group) {
        match chosen {
            Some(c) => g.set("V", Object::Name(c.as_bytes().to_vec())),
            None => {
                g.remove(b"V");
            }
        }
    }
}

fn page_widget(doc: &Document, page: u32, annot_index: u32) -> MutateResult<(ObjectId, ObjectId)> {
    let page_id = page_id_for(doc, page)?;
    let pd = doc.get_dictionary(page_id).map_err(|e| bad(e.to_string()))?;
    let id = match get(doc, pd, b"Annots") {
        Some(Object::Array(a)) => a.get(annot_index as usize).and_then(|o| o.as_reference().ok()),
        _ => None,
    }
    .ok_or_else(|| bad("FIELD_NOT_FOUND"))?;
    let is_widget = doc.get_dictionary(id).is_ok_and(|d| d.get(b"Subtype").and_then(|o| o.as_name()).is_ok_and(|n| n == b"Widget"));
    if !is_widget {
        return Err(bad("FIELD_NOT_FOUND"));
    }
    Ok((page_id, id))
}

/// Creates a form field of `design.kind` on `page` (0-based) in `rect`. A
/// radio button whose name is that of an existing group joins it; any
/// other name must be new.
pub fn add_field(doc: &mut Document, page: u32, rect: &RectPt, design: &FieldDesign) -> MutateResult<()> {
    let d = design;
    check_name(&d.name)?;
    if d.kind == FormFieldKind::Unknown {
        return Err(bad("FIELD_KIND_UNSUPPORTED"));
    }
    let page_id = page_id_for(doc, page)?;
    let native = rect_native(rect, page_view(doc, page_id));
    if native.2 - native.0 < 1.0 || native.3 - native.1 < 1.0 {
        return Err(bad("FIELD_TOO_SMALL"));
    }
    ensure_acroform(doc)?;
    let existing = find_field(doc, &d.name);
    let widget = doc.add_object(dictionary! { "P" => Object::Reference(page_id) });

    if d.kind == FormFieldKind::Radio {
        let group = match existing {
            Some(g) if kind_of(doc, g) == FormFieldKind::Radio => {
                // A group that is its own single widget gets a parent.
                if doc.get_dictionary(g).is_ok_and(|x| x.has(b"Subtype")) {
                    return Err(bad("FIELD_NAME_IN_USE"));
                }
                g
            }
            Some(_) => return Err(bad("FIELD_NAME_IN_USE")),
            None => {
                let (parent, last) = parent_chain(doc, &d.name)?;
                let mut gd = dictionary! { "Kids" => Object::Array(Vec::new()) };
                if let Some(p) = parent {
                    gd.set("Parent", Object::Reference(p));
                }
                let g = doc.add_object(gd);
                apply_field(doc, g, d, &last)?;
                apply_scripts(doc, g, d)?;
                let mut kids = children(doc, parent);
                kids.push(g);
                set_children(doc, parent, kids)?;
                g
            }
        };
        let taken: Vec<String> = widgets_of(doc, group).into_iter().filter_map(|w| widget_on_state(doc, w)).collect();
        let mut on_name = on_state(d, "");
        let mut n = taken.len() + 1;
        while on_name.is_empty() || taken.contains(&on_name) {
            on_name = format!("Choice{n}");
            n += 1;
        }
        apply_widget(doc, widget, d, Some(native))?;
        doc.get_dictionary_mut(widget).map_err(|e| bad(e.to_string()))?.set("Parent", Object::Reference(group));
        let mut kids = children(doc, Some(group));
        kids.push(widget);
        set_children(doc, Some(group), kids)?;
        write_box_appearance(doc, widget, d, &on_name, false)?;
        if d.checked {
            set_radio_value(doc, group, Some(&on_name));
        }
        if d.default_checked {
            doc.get_dictionary_mut(group).map_err(|e| bad(e.to_string()))?.set("DV", Object::Name(on_name.into_bytes()));
        }
    } else {
        if existing.is_some() {
            return Err(bad("FIELD_NAME_IN_USE"));
        }
        let (parent, last) = parent_chain(doc, &d.name)?;
        apply_widget(doc, widget, d, Some(native))?;
        apply_field(doc, widget, d, &last)?;
        apply_scripts(doc, widget, d)?;
        if let Some(p) = parent {
            doc.get_dictionary_mut(widget).map_err(|e| bad(e.to_string()))?.set("Parent", Object::Reference(p));
        }
        let mut kids = children(doc, parent);
        kids.push(widget);
        set_children(doc, parent, kids)?;
        finish_single(doc, widget, d)?;
    }
    append_annot_to_page(doc, page_id, widget)?;
    // In a tagged document the field takes its place in the structure
    // tree; the field that carries the rules is no content.
    if d.name != RULES_FIELD {
        crate::form_tags::tag_widget(doc, widget, page_id);
    }
    Ok(())
}

/// Values and appearance of a field that is its own widget.
fn finish_single(doc: &mut Document, widget: ObjectId, d: &FieldDesign) -> MutateResult<()> {
    match d.kind {
        FormFieldKind::Checkbox => {
            let on_name = on_state(d, "Yes");
            write_box_appearance(doc, widget, d, &on_name, d.checked)?;
            let w = doc.get_dictionary_mut(widget).map_err(|e| bad(e.to_string()))?;
            w.set("V", Object::Name(if d.checked { on_name.as_bytes().to_vec() } else { b"Off".to_vec() }));
            w.set("DV", Object::Name(if d.default_checked { on_name.into_bytes() } else { b"Off".to_vec() }));
        }
        FormFieldKind::Signature => write_plain_appearance(doc, widget, d)?,
        _ => write_text_appearance(doc, widget),
    }
    Ok(())
}

/// Changes the field shown by the widget at `annot_index` of `page`:
/// everything in `design`, and its place when `rect` is given. The kind of
/// a field cannot be changed.
pub fn update_field(doc: &mut Document, page: u32, annot_index: u32, rect: Option<&RectPt>, design: &FieldDesign) -> MutateResult<()> {
    let d = design;
    check_name(&d.name)?;
    let (page_id, widget) = page_widget(doc, page, annot_index)?;
    let field = field_of(doc, widget);
    if kind_of(doc, field) != d.kind {
        return Err(bad("FIELD_KIND_FIXED"));
    }
    let native = rect.map(|r| rect_native(r, page_view(doc, page_id)));
    if native.is_some_and(|n| n.2 - n.0 < 1.0 || n.3 - n.1 < 1.0) {
        return Err(bad("FIELD_TOO_SMALL"));
    }

    // A new name: the field moves to its place in the tree.
    let mut last = partial_name(doc, field).unwrap_or_default();
    if full_name(doc, field) != d.name {
        if find_field(doc, &d.name).is_some() {
            return Err(bad("FIELD_NAME_IN_USE"));
        }
        let old_parent = parent_of(doc, field);
        let kids: Vec<ObjectId> = children(doc, old_parent).into_iter().filter(|k| *k != field).collect();
        set_children(doc, old_parent, kids)?;
        let (parent, new_last) = parent_chain(doc, &d.name)?;
        let fd = doc.get_dictionary_mut(field).map_err(|e| bad(e.to_string()))?;
        match parent {
            Some(p) => fd.set("Parent", Object::Reference(p)),
            None => {
                fd.remove(b"Parent");
            }
        }
        let mut kids = children(doc, parent);
        kids.push(field);
        set_children(doc, parent, kids)?;
        remove_empty_parents(doc, old_parent)?;
        last = new_last;
    }

    apply_widget(doc, widget, d, native)?;
    apply_field(doc, field, d, &last)?;
    apply_scripts(doc, field, d)?;
    match d.kind {
        FormFieldKind::Radio => {
            let was_on = doc.get_dictionary(widget).ok().and_then(|w| get(doc, w, b"AS")).and_then(name_of).is_some_and(|s| s != "Off");
            let old = widget_on_state(doc, widget);
            let taken: Vec<String> = widgets_of(doc, field).into_iter().filter(|w| *w != widget).filter_map(|w| widget_on_state(doc, w)).collect();
            let wanted = on_state(d, old.as_deref().unwrap_or("Choice1"));
            let on_name = if taken.contains(&wanted) { old.clone().unwrap_or(wanted) } else { wanted };
            write_box_appearance(doc, widget, d, &on_name, false)?;
            if d.checked {
                set_radio_value(doc, field, Some(&on_name));
            } else if was_on {
                set_radio_value(doc, field, None);
            }
            let g = doc.get_dictionary_mut(field).map_err(|e| bad(e.to_string()))?;
            let dv_is_this = g.get(b"DV").ok().and_then(name_of).is_some_and(|v| Some(&v) == old.as_ref() || v == on_name);
            if d.default_checked {
                g.set("DV", Object::Name(on_name.into_bytes()));
            } else if dv_is_this {
                g.remove(b"DV");
            }
        }
        _ if field == widget => finish_single(doc, widget, d)?,
        // A field with several widgets: the look is this widget's, the
        // value belongs to all of them.
        FormFieldKind::Checkbox => {
            let on_name = on_state(d, "Yes");
            for w in widgets_of(doc, field) {
                write_box_appearance(doc, w, d, &on_name, d.checked)?;
            }
            let f = doc.get_dictionary_mut(field).map_err(|e| bad(e.to_string()))?;
            f.set("V", Object::Name(if d.checked { on_name.into_bytes() } else { b"Off".to_vec() }));
        }
        FormFieldKind::Signature => write_plain_appearance(doc, widget, d)?,
        _ => {
            for w in widgets_of(doc, field) {
                write_text_appearance(doc, w);
            }
        }
    }
    Ok(())
}

/// Removes fields that have no kids left, upwards from `from`.
fn remove_empty_parents(doc: &mut Document, from: Option<ObjectId>) -> MutateResult<()> {
    let mut cur = from;
    for _ in 0..MAX_DEPTH {
        let Some(id) = cur else { break };
        if !children(doc, Some(id)).is_empty() || doc.get_dictionary(id).is_ok_and(|d| d.has(b"Subtype")) {
            break;
        }
        let parent = parent_of(doc, id);
        let kids: Vec<ObjectId> = children(doc, parent).into_iter().filter(|k| *k != id).collect();
        set_children(doc, parent, kids)?;
        doc.objects.remove(&id);
        cur = parent;
    }
    Ok(())
}

/// Removes the widget at `annot_index` of `page`, and its field when this
/// was its last widget.
pub fn delete_field(doc: &mut Document, page: u32, annot_index: u32) -> MutateResult<()> {
    let (page_id, widget) = page_widget(doc, page, annot_index)?;
    let field = field_of(doc, widget);
    crate::form_tags::untag_widget(doc, widget);

    // Off the page.
    let annots = doc.get_dictionary(page_id).ok().and_then(|p| p.get(b"Annots").ok().cloned());
    let without = |a: &[Object]| -> Vec<Object> { a.iter().filter(|o| o.as_reference().ok() != Some(widget)).cloned().collect() };
    match annots {
        Some(Object::Array(a)) => doc.get_dictionary_mut(page_id).map_err(|e| bad(e.to_string()))?.set("Annots", without(&a)),
        Some(Object::Reference(r)) => {
            if let Ok(Object::Array(a)) = doc.get_object(r).cloned() {
                if let Ok(o) = doc.get_object_mut(r) {
                    *o = Object::Array(without(&a));
                }
            }
        }
        _ => {}
    }

    // Out of the field tree.
    let was_chosen = doc.get_dictionary(widget).ok().and_then(|w| get(doc, w, b"AS")).and_then(name_of).is_some_and(|s| s != "Off");
    let parent = parent_of(doc, widget);
    let kids: Vec<ObjectId> = children(doc, parent).into_iter().filter(|k| *k != widget).collect();
    set_children(doc, parent, kids)?;
    doc.objects.remove(&widget);
    if field != widget {
        if was_chosen && kind_of(doc, field) == FormFieldKind::Radio {
            set_radio_value(doc, field, None);
        }
        remove_empty_parents(doc, Some(field))?;
    } else {
        remove_empty_parents(doc, parent)?;
    }

    // No longer part of the calculation order.
    if let Some(af) = acroform(doc) {
        let gone = |o: &Object| o.as_reference().ok().is_some_and(|r| r == widget || !doc.objects.contains_key(&r));
        let co = doc.get_dictionary(af).ok().and_then(|d| d.get(b"CO").ok().cloned());
        if let Some(Object::Array(a)) = co {
            let kept: Vec<Object> = a.into_iter().filter(|o| !gone(o)).collect();
            if let Ok(d) = doc.get_dictionary_mut(af) {
                d.set("CO", kept);
            }
        }
    }
    crate::prune_unreachable(doc);
    Ok(())
}

/// Sets the tab order of the form fields of `page`. `order` lists the
/// positions in /Annots of the widgets in their new order; they trade
/// places among themselves, so every other annotation keeps its position.
/// `tabs` is the page's /Tabs entry: "R" (rows), "C" (columns), "S"
/// (structure), or `None` to remove it, which leaves the order of /Annots
/// as the tab order.
pub fn set_tab_order(doc: &mut Document, page: u32, order: &[u32], tabs: Option<&str>) -> MutateResult<()> {
    let page_id = page_id_for(doc, page)?;
    if !matches!(tabs, None | Some("R" | "C" | "S")) {
        return Err(bad("TAB_ORDER_INVALID"));
    }
    if !order.is_empty() {
        let pd = doc.get_dictionary(page_id).map_err(|e| bad(e.to_string()))?;
        let (holder, mut annots) = match pd.get(b"Annots") {
            Ok(Object::Reference(r)) => match doc.get_object(*r) {
                Ok(Object::Array(a)) => (Some(*r), a.clone()),
                _ => return Err(bad("FIELD_NOT_FOUND")),
            },
            Ok(Object::Array(a)) => (None, a.clone()),
            _ => return Err(bad("FIELD_NOT_FOUND")),
        };
        let mut slots: Vec<u32> = order.to_vec();
        slots.sort_unstable();
        slots.dedup();
        if slots.len() != order.len() {
            return Err(bad("TAB_ORDER_INVALID"));
        }
        let mut moved = Vec::with_capacity(order.len());
        for i in order {
            // Only form fields take part.
            page_widget(doc, page, *i)?;
            moved.push(annots[*i as usize].clone());
        }
        for (slot, o) in slots.iter().zip(moved) {
            annots[*slot as usize] = o;
        }
        match holder {
            Some(r) => {
                if let Ok(o) = doc.get_object_mut(r) {
                    *o = Object::Array(annots);
                }
            }
            None => doc.get_dictionary_mut(page_id).map_err(|e| bad(e.to_string()))?.set("Annots", annots),
        }
    }
    let pd = doc.get_dictionary_mut(page_id).map_err(|e| bad(e.to_string()))?;
    match tabs {
        Some(t) => pd.set("Tabs", Object::Name(t.as_bytes().to_vec())),
        None => {
            pd.remove(b"Tabs");
        }
    }
    Ok(())
}

/// The /Tabs entry of every page that has one, keyed by page index.
pub fn page_tabs(doc: &Document) -> HashMap<u32, String> {
    let mut out = HashMap::new();
    for (page_no, page_id) in doc.get_pages() {
        let Ok(page) = doc.get_dictionary(page_id) else { continue };
        if let Some(t) = get(doc, page, b"Tabs").and_then(name_of) {
            out.insert(page_no - 1, t);
        }
    }
    out
}

/// Every widget of the document as the designer shows it, keyed by page
/// index and position in the page's /Annots.
pub fn designs(doc: &Document) -> HashMap<(u32, u32), FieldDesign> {
    let mut out = HashMap::new();
    for (page_no, page_id) in doc.get_pages() {
        let Ok(page) = doc.get_dictionary(page_id) else { continue };
        let Some(Object::Array(annots)) = get(doc, page, b"Annots") else { continue };
        for (i, a) in annots.iter().enumerate() {
            let Ok(id) = a.as_reference() else { continue };
            let Ok(w) = doc.get_dictionary(id) else { continue };
            if get(doc, w, b"Subtype").and_then(|o| o.as_name().ok()) != Some(b"Widget".as_slice()) {
                continue;
            }
            out.insert((page_no - 1, i as u32), read_design(doc, id, w));
        }
    }
    out
}

fn read_design(doc: &Document, widget: ObjectId, w: &Dictionary) -> FieldDesign {
    let field = field_of(doc, widget);
    let actions = field_actions(doc, field);
    let script = |key: &[u8]| actions.and_then(|a| a.get(key).ok()).map(|a| script_of(doc, a)).unwrap_or_default();
    let kind = kind_of(doc, field);
    let flags = inherited(doc, field, b"Ff").and_then(number).unwrap_or(0.0) as u32;
    let has = |bit: u32| flags & bit != 0;
    let da = inherited(doc, widget, b"DA")
        .and_then(text)
        .or_else(|| acroform(doc).and_then(|af| doc.get_dictionary(af).ok()).and_then(|d| get(doc, d, b"DA")).and_then(text))
        .map(|s| crate::form_ap::parse_da(&s))
        .unwrap_or_default();
    let (family, bold, italic) = crate::form_ap::classify_font(&da.font);
    let action = read_action(doc, w);
    let tab = match get(doc, w, TAB_KEY.as_bytes()) {
        Some(Object::Dictionary(t)) => Some(t),
        _ => None,
    };
    let tab_text = |key: &[u8]| tab.and_then(|t| get(doc, t, key)).and_then(text).unwrap_or_default();
    let mk = match get(doc, w, b"MK") {
        Some(Object::Dictionary(m)) => Some(m),
        _ => None,
    };
    let bs = match get(doc, w, b"BS") {
        Some(Object::Dictionary(b)) => Some(b),
        _ => None,
    };
    let border_color = mk.and_then(|m| read_color(doc, get(doc, m, b"BC")));
    let string = |key: &[u8]| inherited(doc, field, key).and_then(text).unwrap_or_default();
    let state = |key: &[u8]| inherited(doc, field, key).and_then(name_of);
    let on_name = widget_on_state(doc, widget);
    let (checked, default_checked) = match kind {
        FormFieldKind::Checkbox | FormFieldKind::Radio => (
            get(doc, w, b"AS").and_then(name_of).is_some_and(|s| s != "Off"),
            state(b"DV").is_some_and(|v| v != "Off" && Some(&v) == on_name.as_ref()),
        ),
        _ => (false, false),
    };
    let options = match inherited(doc, field, b"Opt") {
        Some(Object::Array(a)) => a
            .iter()
            .map(|o| match deref(doc, o) {
                Object::Array(pair) if pair.len() >= 2 => FieldOption {
                    export: text(deref(doc, &pair[0])).unwrap_or_default(),
                    label: text(deref(doc, &pair[1])).unwrap_or_default(),
                },
                other => {
                    let s = text(other).unwrap_or_default();
                    FieldOption { export: s.clone(), label: s }
                }
            })
            .collect(),
        _ => Vec::new(),
    };
    let first_value = |key: &[u8]| match inherited(doc, field, key) {
        Some(Object::Array(a)) => a.first().and_then(|v| text(deref(doc, v))).unwrap_or_default(),
        Some(o) => text(o).unwrap_or_default(),
        None => String::new(),
    };
    let text_kind = matches!(kind, FormFieldKind::Text | FormFieldKind::ComboBox | FormFieldKind::ListBox);
    FieldDesign {
        kind,
        name: full_name(doc, field),
        tooltip: string(b"TU"),
        value: if text_kind { first_value(b"V") } else { String::new() },
        default_value: if text_kind { first_value(b"DV") } else { String::new() },
        checked,
        default_checked,
        readonly: has(FF_READONLY),
        required: has(FF_REQUIRED),
        no_export: has(FF_NO_EXPORT),
        visibility: visibility(get(doc, w, b"F").and_then(number).unwrap_or(0.0) as i64),
        multiline: kind == FormFieldKind::Text && has(FF_MULTILINE),
        password: kind == FormFieldKind::Text && has(FF_PASSWORD),
        comb: kind == FormFieldKind::Text && has(FF_COMB),
        no_scroll: kind == FormFieldKind::Text && has(FF_NO_SCROLL),
        max_len: inherited(doc, field, b"MaxLen").and_then(number).map_or(0, |n| n.max(0.0) as u32),
        options,
        editable: has(FF_EDIT),
        sorted: has(FF_SORT),
        multi_select: has(FF_MULTI_SELECT),
        commit_on_change: has(FF_COMMIT_ON_CHANGE),
        export_value: on_name.unwrap_or_default(),
        check_style: mark_style(&mk.and_then(|m| get(doc, m, b"CA")).and_then(text).unwrap_or_default(), kind == FormFieldKind::Radio),
        caption: if kind == FormFieldKind::PushButton { mk.and_then(|m| get(doc, m, b"CA")).and_then(text).unwrap_or_default() } else { String::new() },
        font_family: family.to_string(),
        bold,
        italic,
        font_size: da.size.max(0.0),
        text_color: da.rgb,
        align: inherited(doc, widget, b"Q").and_then(number).map_or(0, |q| q.clamp(0.0, 2.0) as u8),
        border_width: bs.and_then(|b| get(doc, b, b"W")).and_then(number).unwrap_or(if border_color.is_some() { 1.0 } else { 0.0 }),
        border_style: match bs.and_then(|b| get(doc, b, b"S")).and_then(|o| o.as_name().ok()) {
            Some(b"D") => FieldBorderStyle::Dashed,
            Some(b"B") => FieldBorderStyle::Beveled,
            Some(b"I") => FieldBorderStyle::Inset,
            Some(b"U") => FieldBorderStyle::Underline,
            _ => FieldBorderStyle::Solid,
        },
        border_color,
        fill_color: mk.and_then(|m| read_color(doc, get(doc, m, b"BG"))),
        turns: mk.and_then(|m| get(doc, m, b"R")).and_then(number).map_or(0, |r| ((r as i64).rem_euclid(360) / 90) as u8),
        format_script: script(b"F"),
        keystroke_script: script(b"K"),
        validate_script: script(b"V"),
        calculate_script: script(b"C"),
        calc_index: calc_fields(doc).iter().position(|f| *f == field).map(|i| i as u32),
        action: action.kind,
        action_fields: action.fields,
        action_page: action.page,
        action_uri: action.uri,
        action_script: action.script,
        tab_skip: tab.and_then(|t| get(doc, t, b"Skip")).is_some_and(|o| matches!(o, Object::Boolean(true))),
        tab_next: tab_text(b"Next"),
        tab_next_op: tab_text(b"Op"),
        tab_next_value: tab_text(b"Value"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One empty page of 612 × 792, saved and loaded again like a real file.
    fn blank() -> Document {
        let mut doc = Document::with_version("1.7");
        let pages = doc.new_object_id();
        let content = doc.add_object(Stream::new(Dictionary::new(), Vec::new()));
        let page = doc.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => pages,
            "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
            "Contents" => content,
        });
        doc.objects.insert(pages, Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => vec![page.into()], "Count" => 1 }));
        let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages });
        doc.trailer.set("Root", catalog);
        reload(&mut doc)
    }

    fn reload(doc: &mut Document) -> Document {
        let mut bytes = Vec::new();
        doc.save_to(&mut bytes).expect("save");
        Document::load_mem(&bytes).expect("load")
    }

    fn rect(x: f32, y: f32, w: f32, h: f32) -> RectPt {
        RectPt { x0: x, y0: y, x1: x + w, y1: y + h }
    }

    fn design(kind: FormFieldKind, name: &str) -> FieldDesign {
        FieldDesign { kind, name: name.into(), ..Default::default() }
    }

    fn code(r: MutateResult<()>) -> String {
        match r {
            Err(MutateError::Parse(m)) => m,
            other => format!("{other:?}"),
        }
    }

    fn widget_at(doc: &Document, index: u32) -> ObjectId {
        page_widget(doc, 0, index).expect("widget").1
    }

    #[test]
    fn a_text_field_comes_back_as_it_was_described() {
        let mut doc = blank();
        let d = FieldDesign {
            tooltip: "Vor- und Nachname".into(),
            value: "Ärger".into(),
            default_value: "n. n.".into(),
            readonly: true,
            required: true,
            max_len: 20,
            font_family: "Times".into(),
            bold: true,
            font_size: 11.0,
            text_color: [0.2, 0.4, 1.0],
            align: 2,
            fill_color: Some([1.0, 1.0, 0.8]),
            border_width: 2.0,
            border_style: FieldBorderStyle::Dashed,
            visibility: FieldVisibility::NoPrint,
            ..design(FormFieldKind::Text, "kunde.name")
        };
        add_field(&mut doc, 0, &rect(72.0, 100.0, 200.0, 22.0), &d).expect("add");
        let doc = reload(&mut doc);
        let all = designs(&doc);
        assert_eq!(all.len(), 1);
        assert_eq!(all[&(0, 0)], d);

        // Complete without the viewer's help: an appearance, the font in
        // /DR, a parent for the first part of the name, no NeedAppearances.
        let w = widget_at(&doc, 0);
        let wd = doc.get_dictionary(w).unwrap();
        assert!(wd.has(b"AP"));
        assert_eq!(wd.get(b"Rect").unwrap().as_array().unwrap().iter().map(|o| number(o).unwrap()).collect::<Vec<_>>(), vec![72.0, 670.0, 272.0, 692.0]);
        let af = doc.get_dictionary(acroform(&doc).unwrap()).unwrap();
        assert!(!af.has(b"NeedAppearances"));
        let fonts = af.get(b"DR").unwrap().as_dict().unwrap().get(b"Font").unwrap().as_dict().unwrap();
        assert!(fonts.has(b"TiBo"));
        let top = children(&doc, None);
        assert_eq!(top.len(), 1);
        assert_eq!(partial_name(&doc, top[0]).as_deref(), Some("kunde"));
        assert_eq!(children(&doc, Some(top[0])), vec![w]);
    }

    #[test]
    fn names_are_unique_and_checked() {
        let mut doc = blank();
        let r = rect(10.0, 10.0, 100.0, 20.0);
        add_field(&mut doc, 0, &r, &design(FormFieldKind::Text, "a")).unwrap();
        assert_eq!(code(add_field(&mut doc, 0, &r, &design(FormFieldKind::Text, "a"))), "FIELD_NAME_IN_USE");
        assert_eq!(code(add_field(&mut doc, 0, &r, &design(FormFieldKind::Checkbox, "a"))), "FIELD_NAME_IN_USE");
        // A field that is a widget cannot be the parent of another.
        assert_eq!(code(add_field(&mut doc, 0, &r, &design(FormFieldKind::Text, "a.b"))), "FIELD_NAME_IN_USE");
        for bad_name in ["", ".", "a..b", "a."] {
            assert_eq!(code(add_field(&mut doc, 0, &r, &design(FormFieldKind::Text, bad_name))), "FIELD_NAME_INVALID", "{bad_name:?}");
        }
        assert_eq!(code(add_field(&mut doc, 0, &rect(0.0, 0.0, 0.5, 20.0), &design(FormFieldKind::Text, "tiny"))), "FIELD_TOO_SMALL");
        assert_eq!(code(add_field(&mut doc, 0, &r, &design(FormFieldKind::Unknown, "x"))), "FIELD_KIND_UNSUPPORTED");
        assert!(matches!(add_field(&mut doc, 3, &r, &design(FormFieldKind::Text, "p")), Err(MutateError::PageOutOfRange(3, 1))));
        assert_eq!(designs(&doc).len(), 1);
    }

    #[test]
    fn a_check_box_has_both_appearances_and_takes_a_value() {
        let mut doc = blank();
        let d = FieldDesign { checked: true, default_checked: true, export_value: "ja".into(), check_style: CheckStyle::Cross, ..design(FormFieldKind::Checkbox, "agb") };
        add_field(&mut doc, 0, &rect(72.0, 100.0, 14.0, 14.0), &d).unwrap();
        let mut doc = reload(&mut doc);
        assert_eq!(designs(&doc)[&(0, 0)], d);
        let w = widget_at(&doc, 0);
        let wd = doc.get_dictionary(w).unwrap();
        let states = wd.get(b"AP").unwrap().as_dict().unwrap().get(b"N").unwrap().as_dict().unwrap();
        assert!(states.has(b"Off") && states.has(b"ja"));
        assert_eq!(wd.get(b"AS").unwrap().as_name().unwrap(), b"ja");
        assert_eq!(wd.get(b"V").unwrap().as_name().unwrap(), b"ja");

        // The filling code finds the on-state and switches it.
        crate::form::set_field_value(&mut doc, "agb", "Off").unwrap();
        assert!(!designs(&doc)[&(0, 0)].checked);
        crate::form::set_field_value(&mut doc, "agb", "Yes").unwrap();
        assert!(designs(&doc)[&(0, 0)].checked);
    }

    #[test]
    fn radio_buttons_of_one_name_form_a_group() {
        let mut doc = blank();
        let radio = |export: &str, checked: bool| FieldDesign { export_value: export.into(), checked, check_style: CheckStyle::Circle, ..design(FormFieldKind::Radio, "anrede") };
        add_field(&mut doc, 0, &rect(72.0, 100.0, 12.0, 12.0), &radio("Frau", false)).unwrap();
        add_field(&mut doc, 0, &rect(72.0, 120.0, 12.0, 12.0), &radio("Herr", true)).unwrap();
        // The same export value twice would make two buttons one.
        add_field(&mut doc, 0, &rect(72.0, 140.0, 12.0, 12.0), &radio("Herr", false)).unwrap();
        let mut doc = reload(&mut doc);
        let all = designs(&doc);
        assert_eq!(all[&(0, 0)], radio("Frau", false));
        assert_eq!(all[&(0, 1)], radio("Herr", true));
        assert_eq!(all[&(0, 2)], radio("Choice3", false));
        let top = children(&doc, None);
        assert_eq!(top.len(), 1, "one field for the group");
        assert_eq!(doc.get_dictionary(top[0]).unwrap().get(b"V").unwrap().as_name().unwrap(), b"Herr");
        assert_eq!(kind_of(&doc, top[0]), FormFieldKind::Radio);

        // Choosing another button turns the first one off.
        update_field(&mut doc, 0, 0, None, &radio("Frau", true)).unwrap();
        let all = designs(&doc);
        assert!(all[&(0, 0)].checked && !all[&(0, 1)].checked);
        assert_eq!(doc.get_dictionary(top[0]).unwrap().get(b"V").unwrap().as_name().unwrap(), b"Frau");
        // A check box of that name cannot join.
        assert_eq!(code(add_field(&mut doc, 0, &rect(0.0, 0.0, 12.0, 12.0), &design(FormFieldKind::Checkbox, "anrede"))), "FIELD_NAME_IN_USE");
    }

    #[test]
    fn choice_fields_and_buttons() {
        let mut doc = blank();
        let options = vec![FieldOption { export: "de".into(), label: "Deutschland".into() }, FieldOption { export: "Österreich".into(), label: "Österreich".into() }];
        let combo = FieldDesign { options: options.clone(), value: "de".into(), editable: true, sorted: true, ..design(FormFieldKind::ComboBox, "land") };
        let list = FieldDesign { options, multi_select: true, ..design(FormFieldKind::ListBox, "liste") };
        let button = FieldDesign { caption: "Zurücksetzen".into(), fill_color: Some([0.9; 3]), border_style: FieldBorderStyle::Beveled, ..design(FormFieldKind::PushButton, "reset") };
        let sig = design(FormFieldKind::Signature, "unterschrift");
        add_field(&mut doc, 0, &rect(72.0, 100.0, 150.0, 20.0), &combo).unwrap();
        add_field(&mut doc, 0, &rect(72.0, 130.0, 150.0, 60.0), &list).unwrap();
        add_field(&mut doc, 0, &rect(72.0, 200.0, 100.0, 24.0), &button).unwrap();
        add_field(&mut doc, 0, &rect(72.0, 240.0, 200.0, 50.0), &sig).unwrap();
        let doc = reload(&mut doc);
        let all = designs(&doc);
        assert_eq!(all[&(0, 0)], combo);
        assert_eq!(all[&(0, 1)], list);
        assert_eq!(all[&(0, 2)], button);
        // A signature field has no text: its font settings are not stored.
        assert_eq!(all[&(0, 3)], sig);
        for i in 0..4 {
            assert!(doc.get_dictionary(widget_at(&doc, i)).unwrap().has(b"AP"), "widget {i} has an appearance");
        }
        // The caption is drawn.
        let ap = doc.get_dictionary(widget_at(&doc, 2)).unwrap().get(b"AP").unwrap().as_dict().unwrap().get(b"N").unwrap().as_reference().unwrap();
        let content = doc.get_object(ap).unwrap().as_stream().unwrap().decompressed_content().unwrap_or_else(|_| doc.get_object(ap).unwrap().as_stream().unwrap().content.clone());
        assert!(String::from_utf8_lossy(&content).contains("Tj"), "{}", String::from_utf8_lossy(&content));
    }

    #[test]
    fn a_field_is_moved_renamed_and_changed() {
        let mut doc = blank();
        add_field(&mut doc, 0, &rect(72.0, 100.0, 200.0, 22.0), &design(FormFieldKind::Text, "form.alt")).unwrap();
        add_field(&mut doc, 0, &rect(72.0, 140.0, 200.0, 22.0), &design(FormFieldKind::Text, "andere")).unwrap();
        let changed = FieldDesign { readonly: true, value: "x".into(), ..design(FormFieldKind::Text, "neu") };
        update_field(&mut doc, 0, 0, Some(&rect(100.0, 300.0, 50.0, 30.0)), &changed).unwrap();
        let mut doc = reload(&mut doc);
        assert_eq!(designs(&doc)[&(0, 0)], changed);
        let w = widget_at(&doc, 0);
        assert_eq!(doc.get_dictionary(w).unwrap().get(b"Rect").unwrap().as_array().unwrap().iter().map(|o| number(o).unwrap()).collect::<Vec<_>>(), vec![100.0, 462.0, 150.0, 492.0]);
        // The emptied parent "form" is gone; both fields are top-level.
        let names: Vec<_> = children(&doc, None).into_iter().map(|k| partial_name(&doc, k).unwrap()).collect();
        assert_eq!(names, ["andere", "neu"]);

        assert_eq!(code(update_field(&mut doc, 0, 0, None, &design(FormFieldKind::Text, "andere"))), "FIELD_NAME_IN_USE");
        assert_eq!(code(update_field(&mut doc, 0, 0, None, &design(FormFieldKind::Checkbox, "neu"))), "FIELD_KIND_FIXED");
        assert_eq!(code(update_field(&mut doc, 0, 7, None, &design(FormFieldKind::Text, "neu"))), "FIELD_NOT_FOUND");
        // Keeping the name is not a clash with itself.
        update_field(&mut doc, 0, 0, None, &changed).unwrap();
    }

    #[test]
    fn deleting_takes_the_field_out_of_page_and_form() {
        let mut doc = blank();
        add_field(&mut doc, 0, &rect(72.0, 100.0, 200.0, 22.0), &design(FormFieldKind::Text, "gruppe.eins")).unwrap();
        add_field(&mut doc, 0, &rect(72.0, 140.0, 12.0, 12.0), &FieldDesign { checked: true, ..design(FormFieldKind::Radio, "wahl") }).unwrap();
        add_field(&mut doc, 0, &rect(72.0, 160.0, 12.0, 12.0), &design(FormFieldKind::Radio, "wahl")).unwrap();
        let objects = doc.objects.len();

        delete_field(&mut doc, 0, 0).unwrap();
        let mut doc = reload(&mut doc);
        let all = designs(&doc);
        assert_eq!(all.len(), 2);
        assert!(all.values().all(|d| d.name == "wahl"));
        assert_eq!(children(&doc, None).len(), 1, "the parent \"gruppe\" went with its only field");
        assert!(doc.objects.len() < objects);

        // The chosen radio button goes: the group has no value left.
        delete_field(&mut doc, 0, 0).unwrap();
        let group = children(&doc, None)[0];
        assert!(!doc.get_dictionary(group).unwrap().has(b"V"));
        delete_field(&mut doc, 0, 0).unwrap();
        assert!(children(&doc, None).is_empty());
        assert!(designs(&doc).is_empty());
        assert_eq!(code(delete_field(&mut doc, 0, 0)), "FIELD_NOT_FOUND");
    }

    #[test]
    fn the_tab_order_moves_widgets_among_their_places_only() {
        let mut doc = blank();
        for (i, name) in ["a", "b", "c"].iter().enumerate() {
            add_field(&mut doc, 0, &RectPt { x0: 72.0, y0: 72.0 + 40.0 * i as f32, x1: 200.0, y1: 92.0 + 40.0 * i as f32 }, &FieldDesign { name: (*name).into(), ..FieldDesign::default() }).unwrap();
        }
        // A comment between the fields keeps its place.
        let page_id = page_id_for(&doc, 0).unwrap();
        let note = doc.add_object(dictionary! { "Type" => "Annot", "Subtype" => "Text", "Rect" => vec![0.into(), 0.into(), 10.into(), 10.into()] });
        let mut annots = doc.get_dictionary(page_id).unwrap().get(b"Annots").unwrap().as_array().unwrap().clone();
        annots.insert(1, note.into());
        doc.get_dictionary_mut(page_id).unwrap().set("Annots", annots);
        let names = |doc: &Document| -> Vec<String> {
            let d = designs(doc);
            (0..4u32).map(|i| d.get(&(0, i)).map(|f| f.name.clone()).unwrap_or_else(|| "-".into())).collect()
        };
        assert_eq!(names(&doc), ["a", "-", "b", "c"]);

        set_tab_order(&mut doc, 0, &[3, 0, 2], None).unwrap();
        assert_eq!(names(&doc), ["c", "-", "a", "b"]);
        assert!(page_tabs(&doc).is_empty());

        set_tab_order(&mut doc, 0, &[], Some("R")).unwrap();
        assert_eq!(page_tabs(&doc).get(&0).map(String::as_str), Some("R"));
        assert_eq!(names(&doc), ["c", "-", "a", "b"]);

        // Not a field, twice the same, an unknown mode.
        assert!(set_tab_order(&mut doc, 0, &[1, 0], None).is_err());
        assert!(set_tab_order(&mut doc, 0, &[0, 0], None).is_err());
        assert!(set_tab_order(&mut doc, 0, &[], Some("X")).is_err());
    }

    #[test]
    fn scripts_and_the_order_of_calculations_come_back() {
        let mut doc = blank();
        let at = |i: usize| RectPt { x0: 72.0, y0: 72.0 + 30.0 * i as f32, x1: 200.0, y1: 92.0 + 30.0 * i as f32 };
        let named = |name: &str| FieldDesign { name: name.into(), ..FieldDesign::default() };
        add_field(&mut doc, 0, &at(0), &named("menge")).unwrap();
        let sum = FieldDesign {
            calculate_script: "AFSimple_Calculate(\"SUM\", new Array(\"menge\"));".into(),
            format_script: "AFNumber_Format(2, 2, 0, 0, \" €\", false);".into(),
            keystroke_script: "AFNumber_Keystroke(2, 2, 0, 0, \" €\", false);".into(),
            validate_script: "AFRange_Validate(true, 0, false, 0);".into(),
            ..named("summe")
        };
        add_field(&mut doc, 0, &at(1), &sum).unwrap();
        add_field(&mut doc, 0, &at(2), &FieldDesign { calculate_script: "event.value = 1;".into(), ..named("eins") }).unwrap();

        let d = designs(&doc);
        assert_eq!(d[&(0, 1)], FieldDesign { calc_index: Some(0), ..sum.clone() });
        assert_eq!(d[&(0, 0)].calc_index, None);
        let (fields, order) = script_form(&doc);
        assert_eq!(order, ["summe", "eins"]);
        assert_eq!(fields.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["menge", "summe", "eins"]);
        assert_eq!(fields[1].format, sum.format_script);

        set_calc_order(&mut doc, &["eins".into(), "menge".into()]).unwrap();
        assert_eq!(script_form(&doc).1, ["eins", "summe"]);

        // Without a calculation the field leaves the order; other scripts stay.
        update_field(&mut doc, 0, 1, None, &FieldDesign { calculate_script: String::new(), ..sum.clone() }).unwrap();
        let d = designs(&doc);
        assert_eq!((d[&(0, 1)].calc_index, d[&(0, 1)].format_script.as_str()), (None, sum.format_script.as_str()));
        assert_eq!(script_form(&doc).1, ["eins"]);
        update_field(&mut doc, 0, 2, None, &named("eins")).unwrap();
        assert!(script_form(&doc).1.is_empty());
        assert!(!doc.get_dictionary(widget_at(&doc, 2)).unwrap().has(b"AA"));

        // What a field shows can differ from its value.
        update_field(&mut doc, 0, 0, None, &FieldDesign { value: "1234.5".into(), ..named("menge") }).unwrap();
        show_in_field(&mut doc, "menge", "1.234,50").unwrap();
        let w = doc.get_dictionary(widget_at(&doc, 0)).unwrap();
        assert_eq!(text(w.get(b"V").unwrap()).as_deref(), Some("1234.5"));
        let ap = w.get(b"AP").unwrap().as_dict().unwrap().get(b"N").unwrap().as_reference().unwrap();
        let drawn = String::from_utf8_lossy(&doc.get_object(ap).unwrap().as_stream().unwrap().content).to_string();
        assert!(drawn.contains("1.234,50"), "{drawn}");
    }

    #[test]
    fn actions_and_tab_entries_come_back() {
        let mut doc = blank();
        let rect = RectPt { x0: 72.0, y0: 72.0, x1: 200.0, y1: 92.0 };
        let button = |name: &str| FieldDesign { kind: FormFieldKind::PushButton, name: name.into(), caption: "Go".into(), ..FieldDesign::default() };
        let cases = [
            FieldDesign { action: FieldActionKind::Reset, ..button("all") },
            FieldDesign { action: FieldActionKind::Reset, action_fields: vec!["kunde.name".into(), "menge".into()], ..button("some") },
            FieldDesign { action: FieldActionKind::GoToPage, action_page: 0, ..button("page") },
            FieldDesign { action: FieldActionKind::Uri, action_uri: "https://example.org/a?b=1".into(), ..button("link") },
            FieldDesign { action: FieldActionKind::Print, ..button("print") },
            FieldDesign { action: FieldActionKind::NextPage, ..button("next") },
            FieldDesign { action: FieldActionKind::Script, action_script: "app.alert(\"Hallo\");".into(), ..button("js") },
            FieldDesign { tab_skip: true, ..button("skip") },
            FieldDesign { tab_next: "all".into(), tab_next_op: "is".into(), tab_next_value: "Nein".into(), ..button("jump") },
            FieldDesign { tab_next: "all".into(), ..button("always") },
        ];
        for d in &cases {
            add_field(&mut doc, 0, &rect, d).unwrap();
        }
        let back = designs(&doc);
        for (i, d) in cases.iter().enumerate() {
            assert_eq!(&back[&(0, i as u32)], d, "{}", d.name);
        }
        let a = |i: u32| doc.get_dictionary(widget_at(&doc, i)).unwrap().get(b"A").unwrap().as_dict().unwrap().clone();
        assert_eq!(a(0).get(b"S").unwrap().as_name().unwrap(), b"ResetForm");
        assert!(!a(0).has(b"Fields"));
        assert_eq!(a(1).get(b"Fields").unwrap().as_array().unwrap().len(), 2);
        assert_eq!(a(4).get(b"N").unwrap().as_name().unwrap(), b"Print");

        // Without an action the entry goes; so does the tab entry.
        update_field(&mut doc, 0, 0, None, &button("all")).unwrap();
        update_field(&mut doc, 0, 7, None, &button("skip")).unwrap();
        assert!(!doc.get_dictionary(widget_at(&doc, 0)).unwrap().has(b"A"));
        assert!(!doc.get_dictionary(widget_at(&doc, 7)).unwrap().has(b"DocuraTab"));

        // A page that is not there, an address that is none.
        assert!(add_field(&mut doc, 0, &rect, &FieldDesign { action: FieldActionKind::GoToPage, action_page: 5, ..button("far") }).is_err());
        assert!(update_field(&mut doc, 0, 3, None, &FieldDesign { action: FieldActionKind::Uri, action_uri: " ".into(), ..button("link") }).is_err());

        // An action the designer does not offer is left as it is.
        let w = widget_at(&doc, 5);
        doc.get_dictionary_mut(w).unwrap().set("A", dictionary! { "S" => "SubmitForm", "F" => Object::string_literal("https://example.org") });
        assert_eq!(designs(&doc)[&(0, 5)].action, FieldActionKind::None);
        update_field(&mut doc, 0, 5, None, &button("next")).unwrap();
        assert_eq!(doc.get_dictionary(w).unwrap().get(b"A").unwrap().as_dict().unwrap().get(b"S").unwrap().as_name().unwrap(), b"SubmitForm");
    }

    #[test]
    fn rules_live_in_a_hidden_field_that_is_calculated_last() {
        let mut doc = blank();
        let at = |i: usize| RectPt { x0: 72.0, y0: 72.0 + 30.0 * i as f32, x1: 200.0, y1: 92.0 + 30.0 * i as f32 };
        let named = |name: &str| FieldDesign { name: name.into(), ..FieldDesign::default() };
        add_field(&mut doc, 0, &at(0), &named("a")).unwrap();
        assert_eq!(rules_script(&doc), "");
        set_rules_script(&mut doc, "").unwrap();
        assert_eq!(designs(&doc).len(), 1);

        set_rules_script(&mut doc, "/* rules */").unwrap();
        assert_eq!(rules_script(&doc), "/* rules */");
        let d = designs(&doc);
        let rules = d.values().find(|d| d.name == RULES_FIELD).unwrap();
        assert_eq!((rules.visibility, rules.readonly, rules.no_export), (FieldVisibility::Hidden, true, true));

        // A calculation made later still comes before the rules.
        add_field(&mut doc, 0, &at(1), &FieldDesign { calculate_script: "event.value = 1;".into(), ..named("b") }).unwrap();
        assert_eq!(script_form(&doc).1, ["b", RULES_FIELD]);
        set_calc_order(&mut doc, &["b".into()]).unwrap();
        assert_eq!(script_form(&doc).1, ["b", RULES_FIELD]);

        // Changing the script keeps the one field; an empty one removes it.
        set_rules_script(&mut doc, "/* other */").unwrap();
        assert_eq!((rules_script(&doc).as_str(), designs(&doc).len()), ("/* other */", 3));
        set_rules_script(&mut doc, " ").unwrap();
        assert_eq!((rules_script(&doc).as_str(), designs(&doc).len()), ("", 2));
        assert_eq!(script_form(&doc).1, ["b"]);
    }

    #[test]
    fn a_script_locks_requires_and_hides_a_field() {
        let mut doc = blank();
        let rect = RectPt { x0: 72.0, y0: 72.0, x1: 200.0, y1: 92.0 };
        add_field(&mut doc, 0, &rect, &FieldDesign { name: "a".into(), no_export: true, ..FieldDesign::default() }).unwrap();
        let state = |doc: &Document| {
            let d = &designs(doc)[&(0, 0)];
            (d.readonly, d.required, d.visibility, d.no_export)
        };
        set_field_state(&mut doc, "a", Some(true), Some(true), Some(1)).unwrap();
        assert_eq!(state(&doc), (true, true, FieldVisibility::Hidden, true));
        set_field_state(&mut doc, "a", None, Some(false), Some(2)).unwrap();
        assert_eq!(state(&doc), (true, false, FieldVisibility::NoPrint, true));
        set_field_state(&mut doc, "a", Some(false), None, Some(0)).unwrap();
        assert_eq!(state(&doc), (false, false, FieldVisibility::Visible, true));
        set_field_state(&mut doc, "a", None, None, Some(3)).unwrap();
        assert_eq!(state(&doc).2, FieldVisibility::PrintOnly);
        assert!(set_field_state(&mut doc, "nobody", Some(true), None, None).is_err());
    }
}
