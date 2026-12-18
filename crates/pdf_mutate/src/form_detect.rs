//! Finds places on a page that look like form fields: boxes and lines
//! somebody drew to be written into, and small squares to be ticked. The
//! form designer offers them as suggestions (#74).
//!
//! Only what the page's own content stream draws is looked at: stroked
//! rectangles and straight lines. Content inside form XObjects, images
//! (a scanned form) and filled shapes are not.

use lopdf::content::Content;
use lopdf::{Document, Object};
use pdf_types::{FormFieldKind, RectPt};

use crate::annotations::{page_id_for, page_view};
use crate::MutateResult;

/// A place that looks like a field. `rect` is in the displayed page, in
/// points from its top left corner, like every rectangle of the app.
#[derive(Debug, Clone)]
pub struct DetectedField {
    pub kind: FormFieldKind,
    pub rect: RectPt,
}

/// Suggestions per page are capped: a page of graph paper is no form.
const MAX_FIELDS: usize = 200;
/// A square this small to this large is a box to tick.
const BOX_MIN: f32 = 5.0;
const BOX_MAX: f32 = 24.0;
/// A line or box at least this long takes text.
const TEXT_MIN_WIDTH: f32 = 30.0;
/// Height of the field put on a line, when nothing above is closer.
const LINE_FIELD_HEIGHT: f32 = 16.0;

type Matrix = [f32; 6];

fn concat(m: &Matrix, n: &Matrix) -> Matrix {
    [
        m[0] * n[0] + m[1] * n[2],
        m[0] * n[1] + m[1] * n[3],
        m[2] * n[0] + m[3] * n[2],
        m[2] * n[1] + m[3] * n[3],
        m[4] * n[0] + m[5] * n[2] + n[4],
        m[4] * n[1] + m[5] * n[3] + n[5],
    ]
}

fn apply(m: &Matrix, x: f32, y: f32) -> (f32, f32) {
    (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5])
}

fn num(o: &Object) -> Option<f32> {
    match o {
        Object::Integer(i) => Some(*i as f32),
        Object::Real(r) => Some(*r),
        _ => None,
    }
}

/// An upright rectangle in PDF user space: (x0, y0, x1, y1), x0 < x1,
/// y0 < y1.
type Rect = (f32, f32, f32, f32);

/// What the content stream strokes: upright rectangles, and horizontal
/// and vertical lines as flat rectangles.
#[derive(Default)]
struct Drawn {
    rects: Vec<Rect>,
    horizontal: Vec<Rect>,
    vertical: Vec<Rect>,
}

const STRAIGHT: f32 = 0.6;

impl Drawn {
    /// Takes one subpath (its corner points, in user space).
    fn subpath(&mut self, points: &[(f32, f32)], closed: bool) {
        let mut pts = points.to_vec();
        if pts.len() >= 2 && closed && pts.first() != pts.last() {
            pts.push(pts[0]);
        }
        let upright = pts.windows(2).all(|w| (w[0].0 - w[1].0).abs() < STRAIGHT || (w[0].1 - w[1].1).abs() < STRAIGHT);
        if pts.len() == 5 && pts[0] == pts[4] && upright {
            let xs = pts.iter().map(|p| p.0);
            let ys = pts.iter().map(|p| p.1);
            let r = (xs.clone().fold(f32::MAX, f32::min), ys.clone().fold(f32::MAX, f32::min), xs.fold(f32::MIN, f32::max), ys.fold(f32::MIN, f32::max));
            if r.2 - r.0 > STRAIGHT && r.3 - r.1 > STRAIGHT {
                self.rects.push(r);
                return;
            }
        }
        for w in pts.windows(2) {
            let (a, b) = (w[0], w[1]);
            let r = (a.0.min(b.0), a.1.min(b.1), a.0.max(b.0), a.1.max(b.1));
            if r.3 - r.1 < STRAIGHT && r.2 - r.0 >= 4.0 {
                self.horizontal.push(r);
            } else if r.2 - r.0 < STRAIGHT && r.3 - r.1 >= 4.0 {
                self.vertical.push(r);
            }
        }
    }
}

/// Reads what the content stream of the page strokes.
fn drawn(content: &[u8]) -> Drawn {
    let mut out = Drawn::default();
    let Ok(content) = Content::decode(content) else { return out };
    let mut ctm: Matrix = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
    let mut stack: Vec<Matrix> = Vec::new();
    // The path under construction: subpaths with their corner points.
    let mut path: Vec<(Vec<(f32, f32)>, bool)> = Vec::new();
    let mut curved = false;
    for op in &content.operations {
        let n: Vec<f32> = op.operands.iter().filter_map(num).collect();
        match op.operator.as_str() {
            "q" => stack.push(ctm),
            "Q" => ctm = stack.pop().unwrap_or(ctm),
            "cm" if n.len() == 6 => ctm = concat(&[n[0], n[1], n[2], n[3], n[4], n[5]], &ctm),
            "m" if n.len() == 2 => path.push((vec![apply(&ctm, n[0], n[1])], false)),
            "l" if n.len() == 2 => {
                if let Some(sub) = path.last_mut() {
                    sub.0.push(apply(&ctm, n[0], n[1]));
                }
            }
            "re" if n.len() == 4 => {
                let (x, y, w, h) = (n[0], n[1], n[2], n[3]);
                let corners = [(x, y), (x + w, y), (x + w, y + h), (x, y + h)];
                path.push((corners.iter().map(|p| apply(&ctm, p.0, p.1)).collect(), true));
            }
            "h" => {
                if let Some(sub) = path.last_mut() {
                    sub.1 = true;
                }
            }
            "c" | "v" | "y" => curved = true,
            "S" | "s" | "B" | "B*" | "b" | "b*" => {
                let closes = matches!(op.operator.as_str(), "s" | "b" | "b*");
                if !curved {
                    for (points, closed) in &path {
                        out.subpath(points, *closed || closes);
                    }
                }
                path.clear();
                curved = false;
            }
            // A thin filled bar is how many programs draw a line.
            "f" | "F" | "f*" => {
                if !curved {
                    for (points, _) in &path {
                        let xs = points.iter().map(|p| p.0);
                        let ys = points.iter().map(|p| p.1);
                        let r = (xs.clone().fold(f32::MAX, f32::min), ys.clone().fold(f32::MAX, f32::min), xs.fold(f32::MIN, f32::max), ys.fold(f32::MIN, f32::max));
                        if points.len() == 4 && r.3 - r.1 < 1.6 && r.2 - r.0 >= 4.0 {
                            out.horizontal.push(r);
                        } else if points.len() == 4 && r.2 - r.0 < 1.6 && r.3 - r.1 >= 4.0 {
                            out.vertical.push(r);
                        }
                    }
                }
                path.clear();
                curved = false;
            }
            "n" => {
                path.clear();
                curved = false;
            }
            _ => {}
        }
    }
    out
}

fn overlap(a: &Rect, b: &Rect) -> f32 {
    let w = a.2.min(b.2) - a.0.max(b.0);
    let h = a.3.min(b.3) - a.1.max(b.1);
    if w <= 0.0 || h <= 0.0 {
        return 0.0;
    }
    let smaller = ((a.2 - a.0) * (a.3 - a.1)).min((b.2 - b.0) * (b.3 - b.1));
    if smaller <= 0.0 { 0.0 } else { w * h / smaller }
}

/// The fields the drawing suggests, in user space.
fn suggest(d: &Drawn, page: Rect) -> Vec<(FormFieldKind, Rect)> {
    let mut out: Vec<(FormFieldKind, Rect)> = Vec::new();
    for r in &d.rects {
        let (w, h) = (r.2 - r.0, r.3 - r.1);
        if (BOX_MIN..=BOX_MAX).contains(&w) && (BOX_MIN..=BOX_MAX).contains(&h) && (w - h).abs() <= 0.25 * w.max(h) {
            out.push((FormFieldKind::Checkbox, *r));
        } else if w >= TEXT_MIN_WIDTH && (9.0..=200.0).contains(&h) && w < 0.98 * (page.2 - page.0) {
            // Inside the frame, so the frame stays visible.
            out.push((FormFieldKind::Text, (r.0 + 1.0, r.1 + 1.0, r.2 - 1.0, r.3 - 1.0)));
        }
    }
    // Lines to write on. Edges of the boxes above are not such lines.
    let on_box = |l: &Rect| d.rects.iter().any(|r| ((l.1 - r.1).abs() < 1.5 || (l.1 - r.3).abs() < 1.5) && l.0 >= r.0 - 1.5 && l.2 <= r.2 + 1.5);
    let mut lines: Vec<Rect> = d.horizontal.iter().filter(|l| l.2 - l.0 >= TEXT_MIN_WIDTH && !on_box(l)).copied().collect();
    lines.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.total_cmp(&b.0)));
    lines.dedup_by(|a, b| (a.1 - b.1).abs() < 1.0 && (a.0 - b.0).abs() < 1.0 && (a.2 - b.2).abs() < 1.0);
    for l in &lines {
        // The top edge of a ruled table: its cells are below, not above.
        let hangs = |v: &Rect, at: f32| (at - l.1).abs() < 1.5 && v.0 >= l.0 - 1.5 && v.0 <= l.2 + 1.5;
        if d.vertical.iter().any(|v| hangs(v, v.3)) && !d.vertical.iter().any(|v| hangs(v, v.1)) {
            continue;
        }
        // Room above the line: up to the next thing drawn there.
        let above = d
            .horizontal
            .iter()
            .map(|o| (o.0, o.2, o.1))
            .chain(d.rects.iter().map(|r| (r.0, r.2, r.1)))
            .filter(|(x0, x1, y)| *y > l.1 + 4.0 && *x0 < l.2 && *x1 > l.0)
            .map(|(_, _, y)| y - l.1)
            .fold(f32::MAX, f32::min);
        let height = LINE_FIELD_HEIGHT.min(above - 2.0);
        if height < 8.0 {
            continue;
        }
        let (bottom, top) = (l.1 + 1.0, l.1 + 1.0 + height);
        // Vertical lines through the row make columns of it.
        let mut cuts: Vec<f32> = d.vertical.iter().filter(|v| v.1 <= bottom + 1.0 && v.3 >= top - 3.0 && v.0 > l.0 + 2.0 && v.0 < l.2 - 2.0).map(|v| v.0).collect();
        cuts.sort_by(f32::total_cmp);
        cuts.dedup_by(|a, b| (*a - *b).abs() < 2.0);
        let mut left = l.0;
        for right in cuts.into_iter().chain([l.2]) {
            if right - left >= 20.0 {
                let pad = if left > l.0 { 1.5 } else { 0.0 };
                out.push((FormFieldKind::Text, (left + pad, bottom, right - if right < l.2 { 1.5 } else { 0.0 }, top)));
            }
            left = right;
        }
    }
    // One suggestion per place: the first found stays.
    let mut kept: Vec<(FormFieldKind, Rect)> = Vec::new();
    for s in out {
        let inside = s.1 .0 >= page.0 - 1.0 && s.1 .1 >= page.1 - 1.0 && s.1 .2 <= page.2 + 1.0 && s.1 .3 <= page.3 + 1.0;
        if inside && kept.iter().all(|k| overlap(&k.1, &s.1) < 0.5) {
            kept.push(s);
        }
    }
    kept
}

/// A point of PDF user space in the displayed page (inverse of
/// `point_to_pdf_space`).
fn to_view(x: f32, y: f32, vb: [f32; 4], rot: i32) -> (f32, f32) {
    let (w, h) = (vb[2] - vb[0], vb[3] - vb[1]);
    let (xu, yu) = (x - vb[0], vb[3] - y);
    match rot {
        90 => (h - yu, xu),
        180 => (w - xu, h - yu),
        270 => (yu, w - xu),
        _ => (xu, yu),
    }
}

/// The places of `page` that look like form fields and carry none yet, in
/// reading order.
pub fn detect_fields(doc: &Document, page: u32) -> MutateResult<Vec<DetectedField>> {
    let page_id = page_id_for(doc, page)?;
    let view = page_view(doc, page_id);
    let content = doc.get_page_content(page_id);
    let found = suggest(&drawn(&content), (view.0[0], view.0[1], view.0[2], view.0[3]));
    // Where fields already are.
    let taken: Vec<Rect> = doc
        .get_page_annotations(page_id)
        .unwrap_or_default()
        .into_iter()
        .filter(|a| a.get(b"Subtype").and_then(|s| s.as_name()).is_ok_and(|s| s == b"Widget"))
        .filter_map(|a| match a.get(b"Rect").ok()? {
            Object::Array(r) if r.len() == 4 => {
                let v: Vec<f32> = r.iter().filter_map(num).collect();
                (v.len() == 4).then(|| (v[0].min(v[2]), v[1].min(v[3]), v[0].max(v[2]), v[1].max(v[3])))
            }
            _ => None,
        })
        .collect();
    let mut out: Vec<DetectedField> = found
        .into_iter()
        .filter(|(_, r)| taken.iter().all(|t| overlap(t, r) < 0.3))
        .map(|(kind, r)| {
            let (a, b) = (to_view(r.0, r.1, view.0, view.1), to_view(r.2, r.3, view.0, view.1));
            DetectedField { kind, rect: RectPt { x0: a.0.min(b.0), y0: a.1.min(b.1), x1: a.0.max(b.0), y1: a.1.max(b.1) } }
        })
        .collect();
    // Rows from the top, in a row from the left.
    out.sort_by(|a, b| {
        let same_row = (a.rect.y0 - b.rect.y0).abs() < 6.0;
        if same_row { a.rect.x0.total_cmp(&b.rect.x0) } else { a.rect.y0.total_cmp(&b.rect.y0) }
    });
    out.truncate(MAX_FIELDS);
    Ok(out)
}

/// A name for a suggested field from the text next to it: `texts` are the
/// pieces of text of the page with their places (displayed page, points).
/// A box to tick is named by the text to its right, a text field by the
/// text to its left, else by the text just above or below. Empty when
/// nothing is near.
pub fn name_from_label(field: &DetectedField, texts: &[(String, RectPt)]) -> String {
    let r = &field.rect;
    let shared = |a0: f32, a1: f32, b0: f32, b1: f32| (a1.min(b1) - a0.max(b0)).max(0.0);
    // The nearest label so far: what it costs, and its place in `texts`.
    let mut best: Option<(f32, usize)> = None;
    for (i, (text, t)) in texts.iter().enumerate() {
        // Lines of underscores and dots are drawing, not a label.
        if !text.chars().any(char::is_alphanumeric) {
            continue;
        }
        let mut offer = |cost: f32| {
            if best.is_none_or(|b| cost < b.0) {
                best = Some((cost, i));
            }
        };
        let row = shared(t.y0, t.y1, r.y0 - 2.0, r.y1 + 2.0) >= 0.5 * (t.y1 - t.y0);
        let column = shared(t.x0, t.x1, r.x0, r.x1) > 0.0;
        let right = t.x0 - r.x1;
        let left = r.x0 - t.x1;
        if field.kind == FormFieldKind::Checkbox {
            if row && (-2.0..40.0).contains(&right) {
                offer(right.max(0.0));
            } else if row && (-2.0..40.0).contains(&left) {
                offer(50.0 + left.max(0.0));
            }
            continue;
        }
        if row && (-2.0..200.0).contains(&left) {
            offer(left.max(0.0));
        } else if column && (-2.0..16.0).contains(&(r.y0 - t.y1)) {
            offer(300.0 + (r.y0 - t.y1).max(0.0) + (t.x0 - r.x0).abs());
        } else if column && (-2.0..16.0).contains(&(t.y0 - r.y1)) {
            offer(400.0 + (t.y0 - r.y1).max(0.0) + (t.x0 - r.x0).abs());
        }
    }
    let Some((_, at)) = best else { return String::new() };
    let label = &texts[at].0;
    // Dots separate the parts of a field name; a label is one part.
    let cleaned: String = label.chars().map(|c| if c == '.' || c.is_control() { ' ' } else { c }).collect();
    let cleaned = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    let cleaned = cleaned.trim_matches(|c: char| !c.is_alphanumeric()).trim();
    cleaned.chars().take(40).collect::<String>().trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use lopdf::{dictionary, Dictionary, Stream};

    fn page_with(content: &str, rotate: i64, annots: Vec<Object>) -> Document {
        let mut doc = Document::with_version("1.7");
        let pages = doc.new_object_id();
        let stream = doc.add_object(Stream::new(Dictionary::new(), content.as_bytes().to_vec()));
        let page = doc.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => pages,
            "MediaBox" => vec![0.into(), 0.into(), 600.into(), 800.into()],
            "Rotate" => rotate,
            "Contents" => stream,
            "Annots" => annots,
        });
        doc.objects.insert(pages, Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => vec![page.into()], "Count" => 1 }));
        let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages });
        doc.trailer.set("Root", catalog);
        doc
    }

    fn found(doc: &Document) -> Vec<(FormFieldKind, [i32; 4])> {
        detect_fields(doc, 0).unwrap().into_iter().map(|f| (f.kind, [f.rect.x0, f.rect.y0, f.rect.x1, f.rect.y1].map(|v| v.round() as i32))).collect()
    }

    #[test]
    fn boxes_lines_and_squares_become_suggestions() {
        let content = "\
            1 w 100 700 200 20 re S\n\
            100 650 12 12 re S\n\
            q 1 0 0 1 300 0 cm 0 650 m 12 650 l 12 662 l 0 662 l h S Q\n\
            100 600 m 300 600 l S\n\
            100 560 200 0.8 re f\n\
            0.9 g 100 500 200 20 re f\n\
            100 450 m 160 480 l S\n\
            100 400 m 110 400 l S\n\
            10 10 580 780 re S\n\
            100 300 m 200 300 200 320 100 320 c S\n";
        let doc = page_with(content, 0, vec![]);
        assert_eq!(
            found(&doc),
            [
                // The frame of the whole page and the filled box are none.
                (FormFieldKind::Text, [101, 81, 299, 99]),
                (FormFieldKind::Checkbox, [100, 138, 112, 150]),
                (FormFieldKind::Checkbox, [300, 138, 312, 150]),
                (FormFieldKind::Text, [100, 183, 300, 199]),
                (FormFieldKind::Text, [100, 223, 300, 239]),
            ]
        );
    }

    #[test]
    fn a_ruled_table_gives_a_field_per_cell() {
        // Three lines 20 apart, crossed by a vertical line at x = 250: two
        // rows of two cells, and nothing above the top edge.
        let content = "100 600 m 400 600 l S 100 620 m 400 620 l S 100 640 m 400 640 l S 250 600 m 250 640 l S 100 600 m 100 640 l S 400 600 m 400 640 l S";
        let doc = page_with(content, 0, vec![]);
        assert_eq!(
            found(&doc),
            [
                (FormFieldKind::Text, [100, 163, 249, 179]),
                (FormFieldKind::Text, [252, 163, 400, 179]),
                (FormFieldKind::Text, [100, 183, 249, 199]),
                (FormFieldKind::Text, [252, 183, 400, 199]),
            ]
        );
    }

    #[test]
    fn a_place_with_a_field_is_not_suggested_again_and_rotation_is_followed() {
        let content = "100 700 200 20 re S 100 650 12 12 re S";
        let mut doc = page_with(content, 0, vec![]);
        let widget = doc.add_object(dictionary! { "Subtype" => "Widget", "Rect" => vec![100.into(), 700.into(), 300.into(), 720.into()] });
        let page_id = page_id_for(&doc, 0).unwrap();
        doc.get_dictionary_mut(page_id).unwrap().set("Annots", vec![Object::Reference(widget)]);
        assert_eq!(found(&doc), [(FormFieldKind::Checkbox, [100, 138, 112, 150])]);

        // Turned by 90 degrees the page is 800 wide; the square moves along.
        let doc = page_with("100 650 12 12 re S", 90, vec![]);
        let f = &detect_fields(&doc, 0).unwrap()[0];
        let back = crate::annotations::rect_native(&f.rect, page_view(&doc, page_id_for(&doc, 0).unwrap()));
        assert_eq!([back.0, back.1, back.2, back.3].map(|v| v.round() as i32), [100, 650, 112, 662]);
    }

    #[test]
    fn names_come_from_the_text_next_to_a_field() {
        let at = |x0: f32, y0: f32, x1: f32, y1: f32| RectPt { x0, y0, x1, y1 };
        let text = DetectedField { kind: FormFieldKind::Text, rect: at(150.0, 100.0, 350.0, 116.0) };
        let tick = DetectedField { kind: FormFieldKind::Checkbox, rect: at(100.0, 200.0, 112.0, 212.0) };
        let texts = vec![
            ("Name, Vorname:".to_string(), at(60.0, 102.0, 140.0, 114.0)),
            ("Antrag".to_string(), at(150.0, 60.0, 200.0, 80.0)),
            ("(Unterschrift)".to_string(), at(150.0, 118.0, 230.0, 128.0)),
            ("Ja, bitte".to_string(), at(116.0, 201.0, 160.0, 211.0)),
            ("Newsletter".to_string(), at(40.0, 201.0, 96.0, 211.0)),
            ("........".to_string(), at(114.0, 201.0, 115.0, 211.0)),
        ];
        assert_eq!(name_from_label(&text, &texts), "Name, Vorname");
        // Without a text to the left: the one below (above is too far).
        assert_eq!(name_from_label(&text, &texts[1..]), "Unterschrift");
        assert_eq!(name_from_label(&tick, &texts), "Ja, bitte");
        assert_eq!(name_from_label(&tick, &texts[..3]), "");
        let dotted = vec![("z. B. Nr.".to_string(), at(60.0, 102.0, 140.0, 114.0))];
        assert_eq!(name_from_label(&text, &dotted), "z B Nr");
    }
}
