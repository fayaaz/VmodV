//! Polyhedron SDFs, generated the way the reference generates them.
//!
//! Port of `modules/polyhedra.js` (MIT, Jaume Sanchez / thespite): the solids
//! are described by their face planes, the vertices are recovered by
//! intersecting plane triples and kept when they lie inside every plane, each
//! face is wound counter-clockwise from outside, and the result is written out
//! as WGSL functions `sdPolyhedron0..3` plus the shared `polyEdge` /
//! `polyFace3` / `polyFace5` helpers.

#![forbid(unsafe_code)]

type V3 = [f32; 3];

/// `(1 + sqrt(5)) / 2`.
const PHI: f32 = (1.0 + 2.236_068) / 2.0;
const EPS: f32 = 1e-6;

fn dot(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: V3, b: V3) -> V3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn scale(a: V3, s: f32) -> V3 {
    [a[0] * s, a[1] * s, a[2] * s]
}

fn length(a: V3) -> f32 {
    dot(a, a).sqrt()
}

fn unit(a: V3) -> V3 {
    scale(a, 1.0 / length(a))
}

/// One solid: its face normals and whether the shader mirrors the point.
struct Solid {
    symmetric: bool,
    normals: &'static [V3],
}

static SOLIDS: &[Solid] = &[
    // Octahedron.
    Solid {
        symmetric: true,
        normals: &[
            [1.0, 1.0, 1.0],
            [-1.0, 1.0, 1.0],
            [1.0, -1.0, 1.0],
            [1.0, 1.0, -1.0],
        ],
    },
    // Icosahedron.
    Solid {
        symmetric: true,
        normals: &[
            [1.0, 1.0, 1.0],
            [-1.0, 1.0, 1.0],
            [1.0, -1.0, 1.0],
            [1.0, 1.0, -1.0],
            [0.0, 1.0, PHI + 1.0],
            [0.0, -1.0, PHI + 1.0],
            [PHI + 1.0, 0.0, 1.0],
            [-PHI - 1.0, 0.0, 1.0],
            [1.0, PHI + 1.0, 0.0],
            [-1.0, PHI + 1.0, 0.0],
        ],
    },
    // Dodecahedron.
    Solid {
        symmetric: true,
        normals: &[
            [0.0, PHI, 1.0],
            [0.0, -PHI, 1.0],
            [1.0, 0.0, PHI],
            [-1.0, 0.0, PHI],
            [PHI, 1.0, 0.0],
            [-PHI, 1.0, 0.0],
        ],
    },
    // Tetrahedron: no opposite faces, so all four are listed.
    Solid {
        symmetric: false,
        normals: &[
            [-1.0, -1.0, -1.0],
            [1.0, 1.0, -1.0],
            [-1.0, 1.0, 1.0],
            [1.0, -1.0, 1.0],
        ],
    },
];

/// Vertices of the solid: every plane triple's intersection point inside all
/// planes.
fn vertices(normals: &[V3], symmetric: bool) -> Vec<V3> {
    let planes: Vec<V3> = if symmetric {
        normals.iter().flat_map(|n| [*n, scale(*n, -1.0)]).collect()
    } else {
        normals.to_vec()
    };

    let mut found: Vec<V3> = Vec::new();
    for i in 0..planes.len() {
        for j in i + 1..planes.len() {
            for k in j + 1..planes.len() {
                let (a, b, c) = (planes[i], planes[j], planes[k]);
                let bc = cross(b, c);
                let det = dot(a, bc);
                if det.abs() < EPS {
                    continue;
                }
                let ca = cross(c, a);
                let ab = cross(a, b);
                let x = scale(
                    [
                        bc[0] + ca[0] + ab[0],
                        bc[1] + ca[1] + ab[1],
                        bc[2] + ca[2] + ab[2],
                    ],
                    1.0 / det,
                );
                let outside = |n: V3| {
                    if symmetric {
                        dot(n, x).abs() > 1.0 + EPS
                    } else {
                        dot(n, x) > 1.0 + EPS
                    }
                };
                if normals.iter().any(|n| outside(*n)) {
                    continue;
                }
                if found.iter().any(|v| length(sub(*v, x)) < EPS) {
                    continue;
                }
                found.push(x);
            }
        }
    }
    found
}

/// The vertices of one face, counter-clockwise from outside.
fn face(normal: V3, all: &[V3]) -> Vec<V3> {
    let mut on: Vec<V3> = all
        .iter()
        .copied()
        .filter(|v| (dot(normal, *v) - 1.0).abs() < EPS)
        .collect();
    let helper = if normal[1].abs() < 0.9 {
        [0.0, 1.0, 0.0]
    } else {
        [1.0, 0.0, 0.0]
    };
    let u = unit(cross(normal, helper));
    let w = cross(normal, u);
    on.sort_by(|a, b| {
        dot(*a, w)
            .atan2(dot(*a, u))
            .partial_cmp(&dot(*b, w).atan2(dot(*b, u)))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    on
}

/// The generated geometry: face normals, their polygons, and where each solid's
/// faces start.
pub struct Polyhedra {
    /// One normal per polygon.
    pub normals: Vec<V3>,
    /// One polygon per face (vertices, CCW from outside).
    pub polygons: Vec<Vec<V3>>,
    /// `first_face[i]` is solid `i`'s first polygon.
    pub first_face: Vec<usize>,
}

/// Build the polyhedra table.
pub fn build() -> Polyhedra {
    let mut normals = Vec::new();
    let mut polygons = Vec::new();
    let mut first_face = vec![0];
    for solid in SOLIDS {
        let unit_normals: Vec<V3> = solid.normals.iter().map(|n| unit(*n)).collect();
        let all = vertices(&unit_normals, solid.symmetric);
        for n in unit_normals {
            normals.push(n);
            polygons.push(face(n, &all));
        }
        first_face.push(normals.len());
    }
    Polyhedra {
        normals,
        polygons,
        first_face,
    }
}

fn f(x: f32) -> String {
    format!("{x:.8}")
}

fn v3(v: V3) -> String {
    format!("vec3<f32>({}, {}, {})", f(v[0]), f(v[1]), f(v[2]))
}

fn solid_function(polyhedra: &Polyhedra, solid: usize) -> String {
    let mut faces = Vec::new();
    for i in polyhedra.first_face[solid]..polyhedra.first_face[solid + 1] {
        faces.push((polyhedra.normals[i], &polyhedra.polygons[i]));
    }

    let symmetric = SOLIDS[solid].symmetric;
    let planes: Vec<String> = faces
        .iter()
        .map(|(normal, _)| {
            if symmetric {
                format!("abs(dot(p, {}))", v3(*normal))
            } else {
                format!("dot(p, {})", v3(*normal))
            }
        })
        .collect();
    let plane = planes[1..]
        .iter()
        .fold(planes[0].clone(), |acc, term| format!("max({acc}, {term})"));
    let calls: Vec<String> = faces
        .iter()
        .map(|(normal, polygon)| {
            let verts: Vec<String> = polygon.iter().map(|v| v3(*v)).collect();
            format!(
                "  d = min(d, polyFace{}(p, {}, r, {}, {}));",
                polygon.len(),
                v3(*normal),
                if symmetric { "true" } else { "false" },
                verts.join(", ")
            )
        })
        .collect();

    format!(
        "fn sdPolyhedron{solid}(p: vec3<f32>, r: f32, clipFar: f32) -> f32 {{
  // Rounding can shrink the solid to a point, whose edges have no length.
  if (r < 1e-4) {{ return length(p) - r; }}
  let plane = {plane} - r;
  if (plane <= 0.0 || plane >= clipFar) {{ return plane; }}
  var d = 1e18;
{}
  return sqrt(d);
}}",
        calls.join("\n")
    )
}

/// The WGSL chunk `shapes.wgsl` splices in (`polyhedronDistance` in the
/// reference).
pub fn wgsl() -> String {
    let polyhedra = build();
    let solids: Vec<String> = (0..SOLIDS.len())
        .map(|solid| solid_function(&polyhedra, solid))
        .collect();

    format!(
        "struct PolyEdge {{
  d: f32,
  inside: bool,
}}

fn polyEdge(s: vec3<f32>, n: vec3<f32>, a: vec3<f32>, b: vec3<f32>, inside: bool) -> PolyEdge {{
  let ab = b - a;
  let sa = s - a;
  var outInside = inside;
  if (dot(cross(ab, sa), n) < 0.0) {{ outInside = false; }}
  let c = sa - ab * clamp(dot(sa, ab) / max(dot(ab, ab), 1e-12), 0.0, 1.0);
  return PolyEdge(dot(c, c), outInside);
}}

fn polyFace3(p: vec3<f32>, n: vec3<f32>, r: f32, mirror: bool, a: vec3<f32>, b: vec3<f32>, c: vec3<f32>) -> f32 {{
  let q = select(p, -p, mirror && dot(p, n) < 0.0);
  let h = dot(q, n) - r;
  if (h <= 0.0) {{ return 1e18; }}
  let s = q - h * n;
  var inside = true;
  var e = 1e18;
  var edge = polyEdge(s, n, a * r, b * r, inside);
  inside = edge.inside; e = min(e, edge.d);
  edge = polyEdge(s, n, b * r, c * r, inside);
  inside = edge.inside; e = min(e, edge.d);
  edge = polyEdge(s, n, c * r, a * r, inside);
  inside = edge.inside; e = min(e, edge.d);
  return h * h + select(e, 0.0, inside);
}}

fn polyFace5(p: vec3<f32>, n: vec3<f32>, r: f32, mirror: bool, a: vec3<f32>, b: vec3<f32>, c: vec3<f32>, d: vec3<f32>, e5: vec3<f32>) -> f32 {{
  let q = select(p, -p, mirror && dot(p, n) < 0.0);
  let h = dot(q, n) - r;
  if (h <= 0.0) {{ return 1e18; }}
  let s = q - h * n;
  var inside = true;
  var e = 1e18;
  var edge = polyEdge(s, n, a * r, b * r, inside);
  inside = edge.inside; e = min(e, edge.d);
  edge = polyEdge(s, n, b * r, c * r, inside);
  inside = edge.inside; e = min(e, edge.d);
  edge = polyEdge(s, n, c * r, d * r, inside);
  inside = edge.inside; e = min(e, edge.d);
  edge = polyEdge(s, n, d * r, e5 * r, inside);
  inside = edge.inside; e = min(e, edge.d);
  edge = polyEdge(s, n, e5 * r, a * r, inside);
  inside = edge.inside; e = min(e, edge.d);
  return h * h + select(e, 0.0, inside);
}}

{}",
        solids.join("\n\n")
    )
}

/// The golden angle the reference's `PHI` implies is only used for geometry
/// generation; keep the constant referenced so a future solid can use it.
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_the_four_solids() {
        let polyhedra = build();
        assert_eq!(polyhedra.first_face.len(), 5);
        // Octahedron: 4 normals mirrored in the shader -> 4 triangles.
        assert_eq!(polyhedra.first_face[1], 4);
        for polygon in &polyhedra.polygons[..4] {
            assert_eq!(polygon.len(), 3);
        }
        // Icosahedron: 10 normals -> 10 triangles (the shader mirrors).
        assert_eq!(polyhedra.first_face[2] - polyhedra.first_face[1], 10);
        // Dodecahedron: 6 normals -> 6 pentagons.
        assert_eq!(polyhedra.first_face[3] - polyhedra.first_face[2], 6);
        for polygon in &polyhedra.polygons[polyhedra.first_face[2]..polyhedra.first_face[3]] {
            assert_eq!(polygon.len(), 5);
        }
        // Tetrahedron: 4 faces, no mirroring.
        assert_eq!(polyhedra.first_face[4] - polyhedra.first_face[3], 4);
    }

    #[test]
    fn every_face_vertex_lies_on_its_plane() {
        let polyhedra = build();
        for (normal, polygon) in polyhedra.normals.iter().zip(&polyhedra.polygons) {
            assert!(!polygon.is_empty());
            for vertex in polygon {
                assert!((dot(*normal, *vertex) - 1.0).abs() < 1e-5);
            }
        }
    }

    #[test]
    fn wgsl_declares_every_solid_and_helper() {
        let wgsl = wgsl();
        assert!(wgsl.contains("fn sdPolyhedron0(p: vec3<f32>, r: f32, clipFar: f32) -> f32"));
        assert!(wgsl.contains("fn sdPolyhedron3(p: vec3<f32>, r: f32, clipFar: f32) -> f32"));
        assert!(wgsl.contains("fn polyFace3("));
        assert!(wgsl.contains("fn polyFace5("));
        assert!(wgsl.contains("fn polyEdge("));
    }
}
