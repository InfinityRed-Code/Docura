//! Dev probe: draws a decoded model (.prc or .u3d) into a PNG with a small
//! software rasterizer, to check geometry, placement, normals and colors
//! without the app.
//!
//!     cargo run --release -p pdf_3d --example scene_png -- in.prc out.png [size] [dx dy dz]
//!
//! The view is orthographic along (dx, dy, dz) (default -1 1 -1, z up).

use pdf_3d::render::RenderScene;

fn load(path: &str) -> Result<RenderScene, String> {
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    if bytes.starts_with(b"PRC") {
        pdf_3d::prc::load(&bytes).map(|m| m.scene).map_err(|e| e.to_string())
    } else {
        let s = pdf_3d::u3d::parse(&bytes).map_err(|e| e.to_string())?;
        Ok(pdf_3d::render::prepare(&s))
    }
}

type V = [f32; 3];
fn sub(a: V, b: V) -> V {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn dot(a: V, b: V) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: V, b: V) -> V {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn unit(a: V) -> V {
    let l = dot(a, a).sqrt().max(1e-20);
    [a[0] / l, a[1] / l, a[2] / l]
}

pub fn draw(scene: &RenderScene, size: u32, dir: V) -> image::RgbImage {
    let fwd = unit(dir);
    let up0 = if fwd[2].abs() > 0.99 { [0.0, 1.0, 0.0] } else { [0.0, 0.0, 1.0] };
    let right = unit(cross(fwd, up0));
    let up = cross(right, fwd);
    let project = |p: V| -> V { [dot(p, right), dot(p, up), dot(p, fwd)] };

    // World-space corners of every triangle with its color and normals.
    struct Tri {
        p: [V; 3],
        n: [V; 3],
        color: V,
    }
    let mut tris = Vec::new();
    for inst in &scene.instances {
        let g = &scene.geometries[inst.geometry as usize];
        let m = &inst.matrix;
        let at = |i: u32| -> V {
            let p = &g.positions[i as usize * 3..i as usize * 3 + 3];
            [
                m[0] * p[0] + m[4] * p[1] + m[8] * p[2] + m[12],
                m[1] * p[0] + m[5] * p[1] + m[9] * p[2] + m[13],
                m[2] * p[0] + m[6] * p[1] + m[10] * p[2] + m[14],
            ]
        };
        let normal = |i: u32| -> Option<V> {
            let n = g.normals.get(i as usize * 3..i as usize * 3 + 3)?;
            Some(unit([m[0] * n[0] + m[4] * n[1] + m[8] * n[2], m[1] * n[0] + m[5] * n[1] + m[9] * n[2], m[2] * n[0] + m[6] * n[1] + m[10] * n[2]]))
        };
        let d = scene.materials[inst.material as usize].diffuse;
        for t in g.indices.as_chunks::<3>().0 {
            let p = [at(t[0]), at(t[1]), at(t[2])];
            let flat = unit(cross(sub(p[1], p[0]), sub(p[2], p[0])));
            let n = [normal(t[0]).unwrap_or(flat), normal(t[1]).unwrap_or(flat), normal(t[2]).unwrap_or(flat)];
            tris.push(Tri { p: p.map(project), n, color: [d[0], d[1], d[2]] });
        }
    }
    let mut img = image::RgbImage::from_pixel(size, size, image::Rgb([255, 255, 255]));
    if tris.is_empty() {
        return img;
    }
    let (mut lo, mut hi) = ([f32::MAX; 2], [f32::MIN; 2]);
    for t in &tris {
        for p in t.p {
            for k in 0..2 {
                lo[k] = lo[k].min(p[k]);
                hi[k] = hi[k].max(p[k]);
            }
        }
    }
    let span = (hi[0] - lo[0]).max(hi[1] - lo[1]).max(1e-9);
    let scale = (size as f32 - 16.0) / span;
    let off = [8.0 + ((size as f32 - 16.0) - (hi[0] - lo[0]) * scale) / 2.0, 8.0 + ((size as f32 - 16.0) - (hi[1] - lo[1]) * scale) / 2.0];
    let mut depth = vec![f32::MAX; (size * size) as usize];
    let light = unit([-fwd[0] + 0.3 * right[0] + 0.4 * up[0], -fwd[1] + 0.3 * right[1] + 0.4 * up[1], -fwd[2] + 0.3 * right[2] + 0.4 * up[2]]);
    for t in &tris {
        let s: Vec<[f32; 3]> = t.p.iter().map(|p| [(p[0] - lo[0]) * scale + off[0], size as f32 - ((p[1] - lo[1]) * scale + off[1]), p[2]]).collect();
        let area = (s[1][0] - s[0][0]) * (s[2][1] - s[0][1]) - (s[2][0] - s[0][0]) * (s[1][1] - s[0][1]);
        if area.abs() < 1e-9 {
            continue;
        }
        let x0 = s.iter().map(|p| p[0]).fold(f32::MAX, f32::min).floor().max(0.0) as u32;
        let x1 = s.iter().map(|p| p[0]).fold(f32::MIN, f32::max).ceil().min(size as f32 - 1.0) as u32;
        let y0 = s.iter().map(|p| p[1]).fold(f32::MAX, f32::min).floor().max(0.0) as u32;
        let y1 = s.iter().map(|p| p[1]).fold(f32::MIN, f32::max).ceil().min(size as f32 - 1.0) as u32;
        for y in y0..=y1 {
            for x in x0..=x1 {
                let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                let w0 = ((s[1][0] - px) * (s[2][1] - py) - (s[2][0] - px) * (s[1][1] - py)) / area;
                let w1 = ((s[2][0] - px) * (s[0][1] - py) - (s[0][0] - px) * (s[2][1] - py)) / area;
                let w2 = 1.0 - w0 - w1;
                if w0 < 0.0 || w1 < 0.0 || w2 < 0.0 {
                    continue;
                }
                let z = w0 * s[0][2] + w1 * s[1][2] + w2 * s[2][2];
                let i = (y * size + x) as usize;
                if z >= depth[i] {
                    continue;
                }
                depth[i] = z;
                let n = unit([
                    w0 * t.n[0][0] + w1 * t.n[1][0] + w2 * t.n[2][0],
                    w0 * t.n[0][1] + w1 * t.n[1][1] + w2 * t.n[2][1],
                    w0 * t.n[0][2] + w1 * t.n[1][2] + w2 * t.n[2][2],
                ]);
                // Two-sided, like the viewer.
                let shade = 0.25 + 0.75 * dot(n, light).abs();
                img.put_pixel(x, y, image::Rgb(t.color.map(|c| (c * shade * 255.0).clamp(0.0, 255.0) as u8)));
            }
        }
    }
    img
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() < 2 {
        eprintln!("usage: scene_png in.prc|in.u3d out.png [size] [dx dy dz]");
        std::process::exit(2);
    }
    let size: u32 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(512);
    let dir = if args.len() >= 6 { [args[3].parse().unwrap(), args[4].parse().unwrap(), args[5].parse().unwrap()] } else { [-1.0, 1.0, -1.0] };
    match load(&args[0]) {
        Ok(scene) => {
            draw(&scene, size, dir).save(&args[1]).expect("write png");
            println!("{}: {} triangles, {} instances, {} tree nodes", args[0], scene.triangle_count(), scene.instances.len(), scene.tree.len());
        }
        Err(e) => {
            eprintln!("{}: {e}", args[0]);
            std::process::exit(1);
        }
    }
}
