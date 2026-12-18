//! Form fields in the structure tree of a tagged PDF (#74).
//!
//! A tagged PDF tells screen readers what is on a page through its
//! structure tree. A form field takes part in it as a `/Form` structure
//! element that points at the field's widget with an object reference
//! (`/OBJR`); the widget names its place in the tree's parent tree with
//! `/StructParent` (ISO 32000-1, 14.7.4.4 and 14.8.4.5). The designer
//! writes both for the fields it makes in a tagged document, and takes
//! them out again with the field. Untagged documents are left as they are.

use lopdf::{dictionary, Dictionary, Document, Object, ObjectId};

/// The structure tree root of a document that says it is tagged.
fn struct_root(doc: &Document) -> Option<ObjectId> {
    let catalog = doc.catalog().ok()?;
    let marked = match catalog.get(b"MarkInfo").ok()? {
        Object::Reference(r) => doc.get_dictionary(*r).ok()?,
        Object::Dictionary(d) => d,
        _ => return None,
    };
    if !matches!(marked.get(b"Marked"), Ok(Object::Boolean(true))) {
        return None;
    }
    catalog.get(b"StructTreeRoot").ok()?.as_reference().ok()
}

fn integer(o: &Object) -> Option<i64> {
    match o {
        Object::Integer(i) => Some(*i),
        _ => None,
    }
}

/// The node of the parent tree that holds the last keys (its /Nums), and
/// the nodes above it down from the tree's root. The tree is made when
/// the structure root has none.
fn last_leaf(doc: &mut Document, root: ObjectId) -> Option<Vec<ObjectId>> {
    let tree = match doc.get_dictionary(root).ok()?.get(b"ParentTree") {
        Ok(Object::Reference(r)) => *r,
        Ok(Object::Dictionary(d)) => {
            // Held inline: give it an object of its own.
            let id = doc.add_object(Object::Dictionary(d.clone()));
            doc.get_dictionary_mut(root).ok()?.set("ParentTree", Object::Reference(id));
            id
        }
        _ => {
            let id = doc.add_object(dictionary! { "Nums" => Vec::<Object>::new() });
            doc.get_dictionary_mut(root).ok()?.set("ParentTree", Object::Reference(id));
            id
        }
    };
    let mut path = vec![tree];
    for _ in 0..32 {
        let node = doc.get_dictionary(*path.last()?).ok()?;
        let kid = match node.get(b"Kids") {
            Ok(Object::Array(kids)) => kids.last().and_then(|k| k.as_reference().ok()),
            Ok(Object::Reference(r)) => match doc.get_object(*r) {
                Ok(Object::Array(kids)) => kids.last().and_then(|k| k.as_reference().ok()),
                _ => None,
            },
            _ => None,
        };
        match kid {
            Some(k) => path.push(k),
            None => return Some(path),
        }
    }
    None
}

/// Every key of the parent tree below `node`.
fn keys(doc: &Document, node: ObjectId, depth: usize, out: &mut Vec<i64>) {
    let Ok(d) = doc.get_dictionary(node) else { return };
    if let Ok(Object::Array(nums)) = d.get(b"Nums") {
        out.extend(nums.chunks(2).filter_map(|pair| integer(&pair[0])));
    }
    if depth < 32 {
        if let Ok(Object::Array(kids)) = d.get(b"Kids") {
            for k in kids.iter().filter_map(|k| k.as_reference().ok()) {
                keys(doc, k, depth + 1, out);
            }
        }
    }
}

/// The element new form fields go under: the document element when the
/// tree has one at its top, else the root itself.
fn home(doc: &Document, root: ObjectId) -> ObjectId {
    let is_document = |id: ObjectId| doc.get_dictionary(id).ok().and_then(|d| d.get(b"S").ok()).and_then(|s| s.as_name().ok()).is_some_and(|s| s == b"Document");
    let top: Vec<ObjectId> = match doc.get_dictionary(root).ok().and_then(|d| d.get(b"K").ok()) {
        Some(Object::Reference(r)) => match doc.get_object(*r) {
            Ok(Object::Array(a)) => a.iter().filter_map(|o| o.as_reference().ok()).collect(),
            _ => vec![*r],
        },
        Some(Object::Array(a)) => a.iter().filter_map(|o| o.as_reference().ok()).collect(),
        _ => Vec::new(),
    };
    top.into_iter().find(|id| is_document(*id)).unwrap_or(root)
}

/// Adds `kid` to the kids (/K) of the structure element or root `parent`.
fn add_kid(doc: &mut Document, parent: ObjectId, kid: ObjectId) {
    let old = doc.get_dictionary(parent).ok().and_then(|d| d.get(b"K").ok().cloned());
    let mut kids = match old {
        Some(Object::Array(a)) => a,
        // An array held in an object of its own: add to it there.
        Some(Object::Reference(r)) if matches!(doc.get_object(r), Ok(Object::Array(_))) => {
            if let Ok(Object::Array(a)) = doc.get_object_mut(r) {
                a.push(Object::Reference(kid));
            }
            return;
        }
        Some(one) => vec![one],
        None => Vec::new(),
    };
    kids.push(Object::Reference(kid));
    if let Ok(d) = doc.get_dictionary_mut(parent) {
        d.set("K", kids);
    }
}

/// Gives the widget its `/Form` structure element when the document is
/// tagged and the widget has none yet. Returns whether one was made.
pub(crate) fn tag_widget(doc: &mut Document, widget: ObjectId, page: ObjectId) -> bool {
    let Some(root) = struct_root(doc) else { return false };
    if doc.get_dictionary(widget).is_ok_and(|w| w.has(b"StructParent")) {
        return false;
    }
    let Some(path) = last_leaf(doc, root) else { return false };
    let mut used = Vec::new();
    keys(doc, path[0], 0, &mut used);
    let next = doc.get_dictionary(root).ok().and_then(|d| d.get(b"ParentTreeNextKey").ok()).and_then(integer).unwrap_or(0);
    let key = next.max(used.into_iter().max().map_or(0, |k| k + 1));

    let parent = home(doc, root);
    let elem = doc.add_object(dictionary! {
        "Type" => "StructElem",
        "S" => "Form",
        "P" => Object::Reference(parent),
        "Pg" => Object::Reference(page),
        "K" => dictionary! { "Type" => "OBJR", "Obj" => Object::Reference(widget), "Pg" => Object::Reference(page) },
    });
    add_kid(doc, parent, elem);

    // The parent tree: the key at the end of its last leaf, and the upper
    // limit of every node on the way there.
    let Some(leaf) = path.last().copied() else { return false };
    if let Ok(d) = doc.get_dictionary_mut(leaf) {
        let mut nums = match d.get(b"Nums") {
            Ok(Object::Array(a)) => a.clone(),
            _ => Vec::new(),
        };
        nums.push(Object::Integer(key));
        nums.push(Object::Reference(elem));
        d.set("Nums", nums);
    }
    for node in &path {
        if let Ok(d) = doc.get_dictionary_mut(*node) {
            if let Ok(Object::Array(limits)) = d.get(b"Limits").cloned() {
                if limits.len() == 2 {
                    d.set("Limits", vec![limits[0].clone(), Object::Integer(key)]);
                }
            }
        }
    }
    if let Ok(d) = doc.get_dictionary_mut(root) {
        d.set("ParentTreeNextKey", key + 1);
    }
    if let Ok(w) = doc.get_dictionary_mut(widget) {
        w.set("StructParent", key);
    }
    true
}

/// Takes pair `key` out of the parent tree below `node`; the structure
/// element it named comes back.
fn take_key(doc: &mut Document, node: ObjectId, key: i64, depth: usize) -> Option<ObjectId> {
    let d = doc.get_dictionary(node).ok()?.clone();
    if let Ok(Object::Array(nums)) = d.get(b"Nums") {
        if let Some(at) = nums.chunks(2).position(|pair| integer(&pair[0]) == Some(key)) {
            let elem = nums.get(at * 2 + 1).and_then(|o| o.as_reference().ok());
            let mut left = nums.clone();
            left.drain(at * 2..(at * 2 + 2).min(left.len()));
            doc.get_dictionary_mut(node).ok()?.set("Nums", left);
            return elem;
        }
    }
    if depth < 32 {
        if let Ok(Object::Array(kids)) = d.get(b"Kids") {
            for k in kids.iter().filter_map(|k| k.as_reference().ok()) {
                if let Some(elem) = take_key(doc, k, key, depth + 1) {
                    return Some(elem);
                }
            }
        }
    }
    None
}

/// Whether the element's only content is the reference to `widget`.
fn only_points_at(elem: &Dictionary, widget: ObjectId) -> bool {
    let points = |o: &Object| matches!(o, Object::Dictionary(k) if k.get(b"Obj").ok().and_then(|x| x.as_reference().ok()) == Some(widget));
    match elem.get(b"K") {
        Ok(Object::Array(a)) => a.len() == 1 && points(&a[0]),
        Ok(o) => points(o),
        Err(_) => false,
    }
}

/// Takes the widget out of the structure tree: its entry in the parent
/// tree, and its structure element when that holds nothing else. Call it
/// before the widget is deleted.
pub(crate) fn untag_widget(doc: &mut Document, widget: ObjectId) {
    let Some(root) = struct_root(doc) else { return };
    let Some(key) = doc.get_dictionary(widget).ok().and_then(|w| w.get(b"StructParent").ok()).and_then(integer) else { return };
    let Some(tree) = doc.get_dictionary(root).ok().and_then(|d| d.get(b"ParentTree").ok()).and_then(|t| t.as_reference().ok()) else { return };
    let elem = take_key(doc, tree, key, 0);
    if let Ok(w) = doc.get_dictionary_mut(widget) {
        w.remove(b"StructParent");
    }
    let Some(elem) = elem else { return };
    let Ok(e) = doc.get_dictionary(elem) else { return };
    // An element with more in it (a label, other content) stays.
    if !e.get(b"S").and_then(|s| s.as_name()).is_ok_and(|s| s == b"Form") || !only_points_at(e, widget) {
        return;
    }
    let parent = e.get(b"P").ok().and_then(|p| p.as_reference().ok());
    doc.objects.remove(&elem);
    let Some(parent) = parent else { return };
    let without = |a: &[Object]| -> Vec<Object> { a.iter().filter(|o| o.as_reference().ok() != Some(elem)).cloned().collect() };
    match doc.get_dictionary(parent).ok().and_then(|d| d.get(b"K").ok().cloned()) {
        Some(Object::Array(a)) => {
            if let Ok(d) = doc.get_dictionary_mut(parent) {
                d.set("K", without(&a));
            }
        }
        Some(Object::Reference(r)) if r == elem => {
            if let Ok(d) = doc.get_dictionary_mut(parent) {
                d.remove(b"K");
            }
        }
        Some(Object::Reference(r)) => {
            if let Ok(Object::Array(a)) = doc.get_object(r).cloned() {
                if let Ok(o) = doc.get_object_mut(r) {
                    *o = Object::Array(without(&a));
                }
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::form_design::{add_field, delete_field, set_rules_script};
    use lopdf::Stream;
    use pdf_types::{FieldDesign, RectPt};

    /// A one-page document; tagged with a document element when `tagged`,
    /// with the parent tree split into `/Kids` when `kids`.
    fn doc(tagged: bool, kids: bool) -> (Document, ObjectId) {
        let mut doc = Document::with_version("1.7");
        let pages = doc.new_object_id();
        let content = doc.add_object(Stream::new(Dictionary::new(), Vec::new()));
        let page = doc.add_object(dictionary! { "Type" => "Page", "Parent" => pages, "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()], "Contents" => content });
        doc.objects.insert(pages, Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => vec![page.into()], "Count" => 1 }));
        let mut catalog = dictionary! { "Type" => "Catalog", "Pages" => pages };
        let root = doc.new_object_id();
        if tagged {
            let para = doc.add_object(dictionary! { "Type" => "StructElem", "S" => "P", "Pg" => page, "K" => 0 });
            let document = doc.add_object(dictionary! { "Type" => "StructElem", "S" => "Document", "P" => root, "K" => Object::Reference(para) });
            let tree = if kids {
                let leaf = doc.add_object(dictionary! { "Limits" => vec![0.into(), 0.into()], "Nums" => vec![0.into(), Object::Array(vec![para.into()])] });
                doc.add_object(dictionary! { "Kids" => vec![Object::Reference(leaf)] })
            } else {
                doc.add_object(dictionary! { "Nums" => vec![0.into(), Object::Array(vec![para.into()])] })
            };
            doc.objects.insert(root, Object::Dictionary(dictionary! { "Type" => "StructTreeRoot", "K" => document, "ParentTree" => tree, "ParentTreeNextKey" => 1 }));
            catalog.set("StructTreeRoot", root);
            catalog.set("MarkInfo", dictionary! { "Marked" => true });
        }
        let catalog = doc.add_object(catalog);
        doc.trailer.set("Root", catalog);
        (doc, root)
    }

    fn field(doc: &mut Document, name: &str, y: f32) {
        add_field(doc, 0, &RectPt { x0: 72.0, y0: y, x1: 200.0, y1: y + 20.0 }, &FieldDesign { name: name.into(), ..FieldDesign::default() }).unwrap();
    }

    /// The `/Form` elements below the document element: the keys of
    /// their widgets.
    fn forms(doc: &Document, root: ObjectId) -> Vec<i64> {
        let document = home(doc, root);
        let Ok(Object::Array(kids)) = doc.get_dictionary(document).unwrap().get(b"K") else { return Vec::new() };
        kids.iter()
            .filter_map(|k| doc.get_dictionary(k.as_reference().ok()?).ok())
            .filter(|e| e.get(b"S").unwrap().as_name().unwrap() == b"Form")
            .map(|e| {
                let widget = e.get(b"K").unwrap().as_dict().unwrap().get(b"Obj").unwrap().as_reference().unwrap();
                doc.get_dictionary(widget).unwrap().get(b"StructParent").unwrap().as_i64().unwrap()
            })
            .collect()
    }

    fn tree_keys(doc: &Document, root: ObjectId) -> Vec<i64> {
        let tree = doc.get_dictionary(root).unwrap().get(b"ParentTree").unwrap().as_reference().unwrap();
        let mut all = Vec::new();
        keys(doc, tree, 0, &mut all);
        all
    }

    #[test]
    fn a_field_in_a_tagged_document_gets_a_form_element_and_loses_it_again() {
        for kids in [false, true] {
            let (mut doc, root) = doc(true, kids);
            field(&mut doc, "a", 72.0);
            field(&mut doc, "b", 110.0);
            assert_eq!(forms(&doc, root), [1, 2], "kids: {kids}");
            assert_eq!(doc.get_dictionary(root).unwrap().get(b"ParentTreeNextKey").unwrap().as_i64().unwrap(), 3);
            // The parent tree leads from each key back to an element.
            assert_eq!(tree_keys(&doc, root), [0, 1, 2]);
            if kids {
                let tree = doc.get_dictionary(root).unwrap().get(b"ParentTree").unwrap().as_reference().unwrap();
                let leaf = doc.get_dictionary(tree).unwrap().get(b"Kids").unwrap().as_array().unwrap()[0].as_reference().unwrap();
                assert_eq!(doc.get_dictionary(leaf).unwrap().get(b"Limits").unwrap().as_array().unwrap()[1].as_i64().unwrap(), 2);
            }
            // The paragraph that was there is still a kid, before the fields.
            let document = home(&doc, root);
            assert_eq!(doc.get_dictionary(document).unwrap().get(b"K").unwrap().as_array().unwrap().len(), 3);

            delete_field(&mut doc, 0, 0).unwrap();
            assert_eq!(forms(&doc, root), [2]);
            assert_eq!(tree_keys(&doc, root), [0, 2]);
            // A key is not given out twice.
            field(&mut doc, "c", 150.0);
            assert_eq!(forms(&doc, root), [2, 3]);
        }
    }

    #[test]
    fn untagged_documents_and_the_rules_field_get_no_element() {
        let (mut plain, _) = doc(false, false);
        field(&mut plain, "a", 72.0);
        assert!(!plain.objects.values().any(|o| matches!(o, Object::Dictionary(d) if d.has(b"StructParent"))));

        let (mut tagged, root) = doc(true, false);
        set_rules_script(&mut tagged, "/* rules */").unwrap();
        assert!(forms(&tagged, root).is_empty());
        set_rules_script(&mut tagged, "").unwrap();
        assert_eq!(tree_keys(&tagged, root), [0]);
    }

    #[test]
    fn a_tree_without_parent_tree_or_document_element_is_completed() {
        let (mut doc, root) = doc(true, false);
        let d = doc.get_dictionary_mut(root).unwrap();
        d.remove(b"ParentTree");
        d.remove(b"ParentTreeNextKey");
        d.remove(b"K");
        field(&mut doc, "a", 72.0);
        let root_dict = doc.get_dictionary(root).unwrap();
        assert_eq!(root_dict.get(b"ParentTreeNextKey").unwrap().as_i64().unwrap(), 1);
        let elem = root_dict.get(b"K").unwrap().as_array().unwrap()[0].as_reference().unwrap();
        let e = doc.get_dictionary(elem).unwrap();
        assert_eq!(e.get(b"S").unwrap().as_name().unwrap(), b"Form");
        assert_eq!(e.get(b"P").unwrap().as_reference().unwrap(), root);
        delete_field(&mut doc, 0, 0).unwrap();
        assert!(doc.get_dictionary(root).unwrap().get(b"K").unwrap().as_array().unwrap().is_empty());
    }
}
