//! Fields created by the form designer (#74) are fields to PDFium: kind,
//! place, value, options and flags come back as written, a filled-in value
//! is drawn, and filling them in works like for any other form. One test
//! function: parallel test threads hang the shared PDFium binding.

use pdf_core::{PdfEngine, RenderRequest};
use pdf_mutate::MutableDoc;
use pdf_pdfium::PdfiumEngine;
use pdf_types::{CheckStyle, FieldDesign, FieldOption, FormFieldInfo, FormFieldKind, PageIndex, RectPt, Rotation, ZoomLevel};

/// One empty Letter page.
fn blank_pdf() -> Vec<u8> {
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << >> >>",
    ];
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (i, body) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend(format!("{} 0 obj\n{body}\nendobj\n", i + 1).bytes());
    }
    let xref = out.len();
    out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).bytes());
    for o in offsets {
        out.extend(format!("{o:010} 00000 n \n").bytes());
    }
    out.extend(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objects.len() + 1).bytes());
    out
}

fn rect(x: f32, y: f32, w: f32, h: f32) -> RectPt {
    RectPt { x0: x, y0: y, x1: x + w, y1: y + h }
}

fn design(kind: FormFieldKind, name: &str) -> FieldDesign {
    FieldDesign { kind, name: name.into(), ..Default::default() }
}

fn field<'a>(fields: &'a [FormFieldInfo], id: &str, nth: usize) -> &'a FormFieldInfo {
    fields.iter().filter(|f| f.id == id).nth(nth).unwrap_or_else(|| panic!("field {id} #{nth} in {:?}", fields.iter().map(|f| &f.id).collect::<Vec<_>>()))
}

/// Share of dark pixels in a rectangle of the page rendered at 100 %.
fn ink(engine: &PdfiumEngine, doc: pdf_types::DocumentId, r: &RectPt) -> f32 {
    let img = engine.render(RenderRequest { document: doc, page: PageIndex(0), zoom: ZoomLevel(1.0), rotation: Rotation::R0 }).expect("render");
    let scale = img.width_px as f32 / 612.0;
    let (mut dark, mut all) = (0u32, 0u32);
    for y in (r.y0 * scale) as u32 + 2..(r.y1 * scale) as u32 - 2 {
        for x in (r.x0 * scale) as u32 + 2..(r.x1 * scale) as u32 - 2 {
            let o = ((y * img.width_px + x) * 4) as usize;
            all += 1;
            if img.rgba[o] < 128 && img.rgba[o + 1] < 128 && img.rgba[o + 2] < 128 {
                dark += 1;
            }
        }
    }
    dark as f32 / all.max(1) as f32
}

#[test]
fn designed_fields_are_form_fields_to_pdfium() {
    let options = vec![FieldOption { export: "de".into(), label: "Deutschland".into() }, FieldOption { export: "at".into(), label: "Österreich".into() }];
    let text_rect = rect(72.0, 100.0, 200.0, 22.0);
    let box_rect = rect(72.0, 140.0, 16.0, 16.0);
    let mut mdoc = MutableDoc::from_bytes(&blank_pdf()).expect("blank pdf");
    mdoc.add_form_field(0, &text_rect, &FieldDesign { value: "Hallo".into(), required: true, font_size: 12.0, ..design(FormFieldKind::Text, "kunde.name") }).unwrap();
    mdoc.add_form_field(0, &box_rect, &FieldDesign { checked: true, check_style: CheckStyle::Square, ..design(FormFieldKind::Checkbox, "agb") }).unwrap();
    mdoc.add_form_field(0, &rect(72.0, 170.0, 14.0, 14.0), &FieldDesign { export_value: "Frau".into(), ..design(FormFieldKind::Radio, "anrede") }).unwrap();
    mdoc.add_form_field(0, &rect(100.0, 170.0, 14.0, 14.0), &FieldDesign { export_value: "Herr".into(), checked: true, ..design(FormFieldKind::Radio, "anrede") }).unwrap();
    mdoc.add_form_field(0, &rect(72.0, 200.0, 150.0, 20.0), &FieldDesign { options: options.clone(), value: "at".into(), ..design(FormFieldKind::ComboBox, "land") }).unwrap();
    mdoc.add_form_field(0, &rect(72.0, 230.0, 150.0, 50.0), &FieldDesign { options, ..design(FormFieldKind::ListBox, "liste") }).unwrap();
    mdoc.add_form_field(0, &rect(72.0, 290.0, 100.0, 24.0), &FieldDesign { caption: "Senden".into(), ..design(FormFieldKind::PushButton, "senden") }).unwrap();
    mdoc.add_form_field(0, &rect(72.0, 330.0, 200.0, 50.0), &design(FormFieldKind::Signature, "unterschrift")).unwrap();
    mdoc.add_form_field(0, &rect(300.0, 100.0, 100.0, 22.0), &FieldDesign { readonly: true, multiline: true, ..design(FormFieldKind::Text, "gesperrt") }).unwrap();
    let bytes = mdoc.to_bytes().expect("save");

    let engine = PdfiumEngine::new().expect("pdfium.dll");
    let doc = engine.open_bytes(bytes.clone()).expect("open");
    let fields = engine.list_form_fields(doc).expect("fields");
    assert_eq!(fields.len(), 9, "{:?}", fields.iter().map(|f| (&f.id, f.kind)).collect::<Vec<_>>());

    let name = field(&fields, "kunde.name", 0);
    assert_eq!((name.kind, name.value.as_deref(), name.required, name.readonly), (FormFieldKind::Text, Some("Hallo"), true, false));
    let r = &name.rect_pt;
    assert!((r.x0 - 72.0).abs() < 0.01 && (r.y0 - 100.0).abs() < 0.01 && (r.x1 - 272.0).abs() < 0.01 && (r.y1 - 122.0).abs() < 0.01, "{r:?}");
    assert_eq!((name.page, name.annot_index), (0, 0));

    let agb = field(&fields, "agb", 0);
    assert_eq!((agb.kind, agb.value.as_deref()), (FormFieldKind::Checkbox, Some("Yes")));
    assert_eq!(field(&fields, "anrede", 0).kind, FormFieldKind::Radio);
    assert_eq!(field(&fields, "anrede", 0).value.as_deref(), Some("Off"));
    assert_eq!(field(&fields, "anrede", 1).value.as_deref(), Some("On"));
    let land = field(&fields, "land", 0);
    assert_eq!((land.kind, land.options.clone()), (FormFieldKind::ComboBox, Some(vec!["Deutschland".to_string(), "Österreich".to_string()])));
    assert_eq!(land.value.as_deref(), Some("Österreich"));
    assert_eq!(field(&fields, "liste", 0).kind, FormFieldKind::ListBox);
    assert_eq!(field(&fields, "senden", 0).kind, FormFieldKind::PushButton);
    assert_eq!(field(&fields, "unterschrift", 0).kind, FormFieldKind::Signature);
    let locked = field(&fields, "gesperrt", 0);
    assert!(locked.readonly && locked.multiline);

    // The appearances are drawn: the text, the square of the checked box.
    assert!(ink(&engine, doc, &text_rect) > 0.01, "the value of the text field is drawn");
    assert!(ink(&engine, doc, &box_rect) > 0.2, "the mark of the check box is drawn");

    // Filling in works as for any form: the check box goes off, the text
    // changes, the other radio button is chosen.
    let mut mdoc = MutableDoc::from_bytes(&bytes).unwrap();
    mdoc.set_form_field("agb", "Off").unwrap();
    mdoc.set_form_field("kunde.name", "Neu").unwrap();
    mdoc.set_form_field("anrede", "radio:0").unwrap();
    engine.reload_bytes(doc, mdoc.to_bytes().unwrap()).expect("reload");
    let fields = engine.list_form_fields(doc).expect("fields");
    assert_eq!(field(&fields, "agb", 0).value.as_deref(), Some("Off"));
    assert_eq!(field(&fields, "kunde.name", 0).value.as_deref(), Some("Neu"));
    assert_eq!(field(&fields, "anrede", 0).value.as_deref(), Some("On"));
    assert_eq!(field(&fields, "anrede", 1).value.as_deref(), Some("Off"));
    assert!(ink(&engine, doc, &box_rect) < 0.05, "the box is empty again");

    // Moved and removed in the designer: PDFium follows.
    let mut mdoc = MutableDoc::from_bytes(&engine.document_bytes(doc).unwrap()).unwrap();
    let moved = rect(300.0, 400.0, 120.0, 30.0);
    let d = mdoc.form_designs()[&(0, 0)].clone();
    mdoc.update_form_field(0, 0, Some(&moved), &FieldDesign { name: "name".into(), ..d }).unwrap();
    mdoc.delete_form_field(0, 1).unwrap();
    engine.reload_bytes(doc, mdoc.to_bytes().unwrap()).expect("reload");
    let fields = engine.list_form_fields(doc).expect("fields");
    assert_eq!(fields.len(), 8);
    assert!(fields.iter().all(|f| f.id != "agb" && f.id != "kunde.name"));
    let r = &field(&fields, "name", 0).rect_pt;
    assert!((r.x0 - 300.0).abs() < 0.01 && (r.y0 - 400.0).abs() < 0.01 && (r.x1 - 420.0).abs() < 0.01 && (r.y1 - 430.0).abs() < 0.01, "{r:?}");
    assert!(ink(&engine, doc, &moved) > 0.005, "the value moved along");
    assert!(ink(&engine, doc, &text_rect) < 0.001, "nothing is left at the old place");
}
