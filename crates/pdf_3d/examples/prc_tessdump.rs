//! Dev probe: raw arrays of the highly compressed tessellations of a file.
use prc::prc_gen::PRC_TYPE_TESS_idConcrete as Tess;
fn main() {
    let path = std::env::args().nth(1).unwrap();
    let max: usize = std::env::args().nth(2).and_then(|s| s.parse().ok()).unwrap_or(3);
    let bytes = std::fs::read(&path).unwrap();
    let opts = prc::common::ParsingOptions { verbose: false, all: false, globals: true, tree: true, tess: true, geom: false, extgeom: false, schema: true, modelfile: true, dump_attachments: false };
    let p = prc::common::prc_describe(&bytes, "x.prc", &opts).unwrap();
    let mut n = 0;
    for (fi, f) in p.fsi.iter().enumerate() {
        for part in &f.tree.parts {
            let b = &part.bounding_box;
            println!("fs{fi} part bbox [{} {} {}]..[{} {} {}] items {}", b.minimum_corner.x.value, b.minimum_corner.y.value, b.minimum_corner.z.value, b.maximum_corner.x.value, b.maximum_corner.y.value, b.maximum_corner.z.value, part.representation_items.len());
        }
        for (ti, t) in f.tess.tess.iter().enumerate() {
            if let Tess::tess_3d_compressed(c) = &t.id_concrete {
                n += 1;
                if n > max { continue; }
                let es = &c.edge_status_array.a;
                let mut hist = [0usize; 8];
                for e in es { hist[(*e as usize) & 7] += 1; }
                println!("fs{fi} tess{ti}: has_faces={} tol={} origin={:?} points={} ({} pts) edge_status={} hist={:?} tri_face={} (max {:?}) ref_size={} is_ref={} (true {}) refs={} recalc={} line_attr={} multi={}",
                    c.has_faces.value, c.tolerance.value, c.origin_array.as_ref().map(|o| [o[0].value, o[1].value, o[2].value]),
                    c.point_array.a.len(), c.point_array.a.len() / 3, es.len(), hist, c.triangle_face_array.a.len(), c.triangle_face_array.a.iter().max(),
                    c.reference_array_size.value, c.point_is_reference_array.a.len(), c.point_is_reference_array.a.iter().filter(|b| **b).count(), c.point_reference_array.a.len(),
                    c.must_recalculate_normals.value, c.line_attribute_array.a.len(), c.is_multiple_line_attribute.value);
                println!("  points[..18]={:?}", &c.point_array.a[..c.point_array.a.len().min(18)]);
                println!("  edge[..40]={:?}", &es[..es.len().min(40)]);
                println!("  is_ref[..40]={:?}", c.point_is_reference_array.a.iter().take(40).map(|b| *b as u8).collect::<Vec<_>>());
                println!("  refs[..30]={:?}", &c.point_reference_array.a[..c.point_reference_array.a.len().min(30)]);
                println!("  face[..40]={:?}", &c.triangle_face_array.a[..c.triangle_face_array.a.len().min(40)]);
            }
        }
    }
    println!("{n} compressed tessellations");
}
