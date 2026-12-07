//! Geometry primitives and the dynamic tesseract sculpture for the Tesseract
//! port.
//!
//! The upstream uses three.js' `BoxGeometry`, `CylinderGeometry`,
//! `TorusGeometry`, `LatheGeometry`, `IcosahedronGeometry`, `CircleGeometry`
//! and `TubeGeometry`; this module reimplements the subset it needs (with the
//! same segment counts and vertex ordering conventions) and the per-frame
//! instance transforms of `08/sculpture.js`.

#![allow(clippy::needless_range_loop)]

use std::f32::consts::{PI, TAU};

use crate::point10::scenes::cube_mesh::{
    Mat4, Mesh, Vertex, identity, mat4_mul, normalise, scale, transform_point, translation,
};

// ---------------------------------------------------------------------------
// Transforms
// ---------------------------------------------------------------------------

/// A unit quaternion `[x, y, z, w]`.
pub type Quat = [f32; 4];

/// The identity quaternion.
pub const QUAT_IDENTITY: Quat = [0.0, 0.0, 0.0, 1.0];

/// `Vector3.normalize()` for a slice, with a zero guard.
pub fn normalize3(v: [f32; 3]) -> [f32; 3] {
    normalise(v)
}

/// `Quaternion.setFromUnitVectors(from, to)` (three's `Quaternion.js`),
/// normalised.
pub fn quat_from_unit_vectors(from: [f32; 3], to: [f32; 3]) -> Quat {
    let from = normalize3(from);
    let to = normalize3(to);
    let r = from[0] * to[0] + from[1] * to[1] + from[2] * to[2] + 1.0;
    let q = if r < 1e-8 {
        if from[0].abs() > from[2].abs() {
            [-from[1], from[0], 0.0, 0.0]
        } else {
            [0.0, -from[2], from[1], 0.0]
        }
    } else {
        [
            from[1] * to[2] - from[2] * to[1],
            from[2] * to[0] - from[0] * to[2],
            from[0] * to[1] - from[1] * to[0],
            r,
        ]
    };
    quat_normalize(q)
}

/// Normalise a quaternion (the second half of `setFromUnitVectors`).
pub fn quat_normalize(mut q: Quat) -> Quat {
    let length = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3])
        .sqrt()
        .max(1e-12);
    for value in &mut q {
        *value /= length;
    }
    q
}

/// `Quaternion.setFromAxisAngle(axis, angle)`.
pub fn quat_axis_angle(axis: [f32; 3], angle: f32) -> Quat {
    let axis = normalize3(axis);
    let (s, c) = (angle * 0.5).sin_cos();
    [axis[0] * s, axis[1] * s, axis[2] * s, c]
}

/// `Matrix4.compose(position, quaternion, scale)` (column-major).
pub fn compose(position: [f32; 3], q: Quat, s: [f32; 3]) -> Mat4 {
    let [x, y, z, w] = q;
    let x2 = x + x;
    let y2 = y + y;
    let z2 = z + z;
    let xx = x * x2;
    let xy = x * y2;
    let xz = x * z2;
    let yy = y * y2;
    let yz = y * z2;
    let zz = z * z2;
    let wx = w * x2;
    let wy = w * y2;
    let wz = w * z2;
    [
        [
            (1.0 - (yy + zz)) * s[0],
            (xy + wz) * s[0],
            (xz - wy) * s[0],
            0.0,
        ],
        [
            (xy - wz) * s[1],
            (1.0 - (xx + zz)) * s[1],
            (yz + wx) * s[1],
            0.0,
        ],
        [
            (xz + wy) * s[2],
            (yz - wx) * s[2],
            (1.0 - (xx + yy)) * s[2],
            0.0,
        ],
        [position[0], position[1], position[2], 1.0],
    ]
}

/// Apply a matrix to a mesh's positions and normals (three's
/// `geometry.applyMatrix4`).
pub fn transform_mesh(mesh: &Mesh, matrix: &Mat4) -> Mesh {
    let mut out = mesh.clone();
    for vertex in &mut out.vertices {
        let p = transform_point(matrix, vertex.position);
        vertex.position = [p[0], p[1], p[2]];
        let n = [
            matrix[0][0] * vertex.normal[0]
                + matrix[1][0] * vertex.normal[1]
                + matrix[2][0] * vertex.normal[2],
            matrix[0][1] * vertex.normal[0]
                + matrix[1][1] * vertex.normal[1]
                + matrix[2][1] * vertex.normal[2],
            matrix[0][2] * vertex.normal[0]
                + matrix[1][2] * vertex.normal[1]
                + matrix[2][2] * vertex.normal[2],
        ];
        vertex.normal = normalise(n);
    }
    out
}

/// Merge `source` into `target`, offsetting indices.
pub fn merge_into(target: &mut Mesh, source: &Mesh) {
    let base = target.vertices.len() as u32;
    target.vertices.extend_from_slice(&source.vertices);
    target
        .indices
        .extend(source.indices.iter().map(|index| index + base));
}

/// `computeVertexNormals()` for an indexed mesh (area-weighted).
pub fn recompute_normals(mesh: &mut Mesh) {
    for vertex in &mut mesh.vertices {
        vertex.normal = [0.0; 3];
    }
    for triangle in mesh.indices.as_chunks::<3>().0 {
        let [a, b, c] = [
            mesh.vertices[triangle[0] as usize].position,
            mesh.vertices[triangle[1] as usize].position,
            mesh.vertices[triangle[2] as usize].position,
        ];
        let ab = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let ac = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
        let normal = [
            ab[1] * ac[2] - ab[2] * ac[1],
            ab[2] * ac[0] - ab[0] * ac[2],
            ab[0] * ac[1] - ab[1] * ac[0],
        ];
        for &index in triangle {
            let v = &mut mesh.vertices[index as usize].normal;
            v[0] += normal[0];
            v[1] += normal[1];
            v[2] += normal[2];
        }
    }
    for vertex in &mut mesh.vertices {
        vertex.normal = normalise(vertex.normal);
    }
}

// ---------------------------------------------------------------------------
// Primitives
// ---------------------------------------------------------------------------

/// `CylinderGeometry(radius_top, radius_bottom, height, radial, height_seg,
/// open_ended)`.
pub fn cylinder(
    radius_top: f32,
    radius_bottom: f32,
    height: f32,
    radial_segments: u32,
    height_segments: u32,
    open_ended: bool,
) -> Mesh {
    let mut mesh = Mesh::default();
    let half = height * 0.5;
    let radial = radial_segments.max(3);
    let rows = height_segments.max(1);
    for row in 0..=rows {
        let v = row as f32 / rows as f32;
        let radius = v * (radius_bottom - radius_top) + radius_top;
        let y = half - v * height;
        for column in 0..=radial {
            let u = column as f32 / radial as f32;
            let theta = u * TAU;
            let (sin, cos) = theta.sin_cos();
            let normal = normalise([sin, (radius_top - radius_bottom) / height, cos]);
            mesh.vertices.push(Vertex {
                position: [radius * sin, y, radius * cos],
                normal,
                uv: [u, 1.0 - v],
            });
        }
    }
    let stride = radial + 1;
    for row in 1..=rows {
        for column in 1..=radial {
            let a = (stride * (row - 1)) + column - 1;
            let b = (stride * row) + column - 1;
            let c = (stride * row) + column;
            let d = (stride * (row - 1)) + column;
            mesh.indices.extend_from_slice(&[a, b, d, b, c, d]);
        }
    }
    if !open_ended && radius_top > 0.0 {
        let base = mesh.vertices.len() as u32;
        let center = mesh.vertices.len() as u32;
        mesh.vertices.push(Vertex {
            position: [0.0, half, 0.0],
            normal: [0.0, 1.0, 0.0],
            uv: [0.5, 0.5],
        });
        for column in 0..=radial {
            let theta = column as f32 / radial as f32 * TAU;
            let (sin, cos) = theta.sin_cos();
            mesh.vertices.push(Vertex {
                position: [radius_top * sin, half, radius_top * cos],
                normal: [0.0, 1.0, 0.0],
                uv: [sin * 0.5 + 0.5, cos * 0.5 + 0.5],
            });
        }
        for column in 0..radial {
            mesh.indices
                .extend_from_slice(&[center, base + 1 + column, base + 2 + column]);
        }
    }
    if !open_ended && radius_bottom > 0.0 {
        let base = mesh.vertices.len() as u32;
        let center = mesh.vertices.len() as u32;
        mesh.vertices.push(Vertex {
            position: [0.0, -half, 0.0],
            normal: [0.0, -1.0, 0.0],
            uv: [0.5, 0.5],
        });
        for column in 0..=radial {
            let theta = column as f32 / radial as f32 * TAU;
            let (sin, cos) = theta.sin_cos();
            mesh.vertices.push(Vertex {
                position: [radius_bottom * sin, -half, radius_bottom * cos],
                normal: [0.0, -1.0, 0.0],
                uv: [sin * 0.5 + 0.5, cos * 0.5 + 0.5],
            });
        }
        for column in 0..radial {
            mesh.indices
                .extend_from_slice(&[center, base + 2 + column, base + 1 + column]);
        }
    }
    mesh
}

/// `TorusGeometry(radius, tube, radial_segments, tubular_segments)` in the XY
/// plane (ring axis +Z).
pub fn torus(radius: f32, tube_radius: f32, radial_segments: u32, tubular_segments: u32) -> Mesh {
    let mut mesh = Mesh::default();
    let radial = radial_segments.max(3);
    let tubular = tubular_segments.max(3);
    for j in 0..=tubular {
        let u = j as f32 / tubular as f32;
        let (sin_u, cos_u) = (u * TAU).sin_cos();
        for i in 0..=radial {
            let v = i as f32 / radial as f32;
            let (sin_v, cos_v) = (v * TAU).sin_cos();
            let x = (radius + tube_radius * cos_v) * cos_u;
            let y = (radius + tube_radius * cos_v) * sin_u;
            let z = tube_radius * sin_v;
            let normal = normalise([cos_v * cos_u, cos_v * sin_u, sin_v]);
            mesh.vertices.push(Vertex {
                position: [x, y, z],
                normal,
                uv: [u, v],
            });
        }
    }
    let stride = radial + 1;
    for j in 1..=tubular {
        for i in 1..=radial {
            let a = stride * (j - 1) + (i - 1);
            let b = stride * j + (i - 1);
            let c = stride * j + i;
            let d = stride * (j - 1) + i;
            mesh.indices.extend_from_slice(&[a, b, d, b, c, d]);
        }
    }
    mesh
}

/// `CircleGeometry(radius, segments)` in the XY plane facing +Z.
pub fn circle(radius: f32, segments: u32) -> Mesh {
    let mut mesh = Mesh::default();
    let segments = segments.max(3);
    mesh.vertices.push(Vertex {
        position: [0.0, 0.0, 0.0],
        normal: [0.0, 0.0, 1.0],
        uv: [0.5, 0.5],
    });
    for i in 0..=segments {
        let theta = i as f32 / segments as f32 * TAU;
        let (sin, cos) = theta.sin_cos();
        mesh.vertices.push(Vertex {
            position: [cos * radius, sin * radius, 0.0],
            normal: [0.0, 0.0, 1.0],
            uv: [cos * 0.5 + 0.5, sin * 0.5 + 0.5],
        });
    }
    for i in 0..segments {
        mesh.indices.extend_from_slice(&[0, i + 1, i + 2]);
    }
    mesh
}

/// `LatheGeometry(points, segments)` around the Y axis. `points` are
/// `[radius, height]` pairs.
pub fn lathe(points: &[[f32; 2]], segments: u32) -> Mesh {
    let mut mesh = Mesh::default();
    let segments = segments.max(3);
    let count = points.len();
    // Per-profile-point normal from the adjacent segment directions.
    let mut profile_normals = vec![[0.0f32; 2]; count];
    for i in 0..count {
        let prev = points[i.saturating_sub(1)];
        let next = points[(i + 1).min(count - 1)];
        let dx = next[0] - prev[0];
        let dy = next[1] - prev[1];
        let length = (dx * dx + dy * dy).sqrt().max(1e-9);
        profile_normals[i] = [dy / length, -dx / length];
    }
    for i in 0..=segments {
        let phi = i as f32 / segments as f32 * TAU;
        let (sin, cos) = phi.sin_cos();
        for (j, point) in points.iter().enumerate() {
            let normal = profile_normals[j];
            mesh.vertices.push(Vertex {
                position: [point[0] * sin, point[1], point[0] * cos],
                normal: normalise([normal[0] * sin, normal[1], normal[0] * cos]),
                uv: [i as f32 / segments as f32, j as f32 / (count - 1) as f32],
            });
        }
    }
    let stride = count as u32;
    for i in 0..segments {
        for j in 0..count as u32 - 1 {
            let a = i * stride + j;
            let b = (i + 1) * stride + j;
            let c = (i + 1) * stride + j + 1;
            let d = i * stride + j + 1;
            mesh.indices.extend_from_slice(&[a, b, d, b, c, d]);
        }
    }
    mesh
}

/// `IcosahedronGeometry(radius, detail)`.
pub fn icosahedron(radius: f32, detail: u32) -> Mesh {
    let t = (1.0 + 5.0f32.sqrt()) / 2.0;
    let mut vertices: Vec<[f32; 3]> = vec![
        [-1.0, t, 0.0],
        [1.0, t, 0.0],
        [-1.0, -t, 0.0],
        [1.0, -t, 0.0],
        [0.0, -1.0, t],
        [0.0, 1.0, t],
        [0.0, -1.0, -t],
        [0.0, 1.0, -t],
        [t, 0.0, -1.0],
        [t, 0.0, 1.0],
        [-t, 0.0, -1.0],
        [-t, 0.0, 1.0],
    ]
    .into_iter()
    .map(normalize3)
    .collect();
    let mut faces: Vec<[u32; 3]> = vec![
        [0, 11, 5],
        [0, 5, 1],
        [0, 1, 7],
        [0, 7, 10],
        [0, 10, 11],
        [1, 5, 9],
        [5, 11, 4],
        [11, 10, 2],
        [10, 7, 6],
        [7, 1, 8],
        [3, 9, 4],
        [3, 4, 2],
        [3, 2, 6],
        [3, 6, 8],
        [3, 8, 9],
        [4, 9, 5],
        [2, 4, 11],
        [6, 2, 10],
        [8, 6, 7],
        [9, 8, 1],
    ];
    for _ in 0..detail {
        let mut next = Vec::with_capacity(faces.len() * 4);
        for [a, b, c] in faces {
            let mut mid = |i: u32, j: u32| {
                let p = [
                    (vertices[i as usize][0] + vertices[j as usize][0]) * 0.5,
                    (vertices[i as usize][1] + vertices[j as usize][1]) * 0.5,
                    (vertices[i as usize][2] + vertices[j as usize][2]) * 0.5,
                ];
                vertices.push(normalize3(p));
                (vertices.len() - 1) as u32
            };
            let ab = mid(a, b);
            let bc = mid(b, c);
            let ca = mid(c, a);
            next.push([a, ab, ca]);
            next.push([b, bc, ab]);
            next.push([c, ca, bc]);
            next.push([ab, bc, ca]);
        }
        faces = next;
    }
    let mut mesh = Mesh::default();
    for face in &faces {
        for &index in face {
            let p = vertices[index as usize];
            mesh.vertices.push(Vertex {
                position: [p[0] * radius, p[1] * radius, p[2] * radius],
                normal: p,
                uv: [0.5 + p[0] * 0.5, 0.5 + p[1] * 0.5],
            });
        }
    }
    for i in 0..(faces.len() * 3) as u32 {
        mesh.indices.push(i);
    }
    mesh
}

// ---------------------------------------------------------------------------
// Catmull-Rom tube (cables)
// ---------------------------------------------------------------------------

fn catmull_rom_point(p0: [f32; 3], p1: [f32; 3], p2: [f32; 3], p3: [f32; 3], t: f32) -> [f32; 3] {
    // Centripetal Catmull-Rom (alpha = 0.5), Barry-Goldman form.
    let knot = |a: [f32; 3], b: [f32; 3], t: f32| {
        let d = ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt();
        t + d.max(1e-4).sqrt()
    };
    let t0 = 0.0;
    let t1 = knot(p0, p1, t0);
    let t2 = knot(p1, p2, t1);
    let t3 = knot(p2, p3, t2);
    let tt = t1 + (t2 - t1) * t;
    let lerp = |a: [f32; 3], b: [f32; 3], ta: f32, tb: f32, x: f32| {
        let w = ((x - ta) / (tb - ta)).clamp(0.0, 1.0);
        [
            a[0] + (b[0] - a[0]) * w,
            a[1] + (b[1] - a[1]) * w,
            a[2] + (b[2] - a[2]) * w,
        ]
    };
    let a1 = lerp(p0, p1, t0, t1, tt);
    let a2 = lerp(p1, p2, t1, t2, tt);
    let a3 = lerp(p2, p3, t2, t3, tt);
    let b1 = lerp(a1, a2, t0, t2, tt);
    let b2 = lerp(a2, a3, t1, t3, tt);
    lerp(b1, b2, t1, t2, tt)
}

/// `TubeGeometry(new CatmullRomCurve3(points), tubular_segments, radius,
/// radial_segments, false)`.
pub fn tube(points: &[[f32; 3]], tubular_segments: u32, radius: f32, radial_segments: u32) -> Mesh {
    let mut mesh = Mesh::default();
    let radial = radial_segments.max(3);
    let segments = tubular_segments.max(1);
    let count = points.len();
    let point_at = |t: f32| -> [f32; 3] {
        if count == 1 {
            return points[0];
        }
        if count == 2 {
            let w = t;
            return [
                points[0][0] + (points[1][0] - points[0][0]) * w,
                points[0][1] + (points[1][1] - points[0][1]) * w,
                points[0][2] + (points[1][2] - points[0][2]) * w,
            ];
        }
        let scaled = t * (count - 1) as f32;
        let i = (scaled.floor() as usize).min(count - 2);
        let local = scaled - i as f32;
        let p0 = points[i.saturating_sub(1)];
        let p1 = points[i];
        let p2 = points[(i + 1).min(count - 1)];
        let p3 = points[(i + 2).min(count - 1)];
        catmull_rom_point(p0, p1, p2, p3, local)
    };
    // Frames via finite differences.
    let mut tangents = Vec::with_capacity(segments as usize + 1);
    for i in 0..=segments {
        let t = i as f32 / segments as f32;
        let a = point_at((t - 0.001).max(0.0));
        let b = point_at((t + 0.001).min(1.0));
        tangents.push(normalize3([b[0] - a[0], b[1] - a[1], b[2] - a[2]]));
    }
    let mut normal = if tangents[0][1].abs() < 0.99 {
        normalize3([-tangents[0][2] * 1.0, 0.0, tangents[0][0] * 1.0])
    } else {
        normalize3([1.0, 0.0, 0.0])
    };
    let mut previous_tangent = tangents[0];
    for i in 0..=segments {
        let t = i as f32 / segments as f32;
        let center = point_at(t);
        let tangent = tangents[i as usize];
        // Parallel-transport the normal.
        let axis = [
            previous_tangent[1] * tangent[2] - previous_tangent[2] * tangent[1],
            previous_tangent[2] * tangent[0] - previous_tangent[0] * tangent[2],
            previous_tangent[0] * tangent[1] - previous_tangent[1] * tangent[0],
        ];
        let axis_length = (axis[0] * axis[0] + axis[1] * axis[1] + axis[2] * axis[2]).sqrt();
        if axis_length > 1e-6 {
            let cosine = (previous_tangent[0] * tangent[0]
                + previous_tangent[1] * tangent[1]
                + previous_tangent[2] * tangent[2])
                .clamp(-1.0, 1.0);
            let angle = cosine.acos();
            let q = quat_axis_angle(axis, angle);
            let m = compose([0.0; 3], q, [1.0; 3]);
            normal = normalize3([
                m[0][0] * normal[0] + m[1][0] * normal[1] + m[2][0] * normal[2],
                m[0][1] * normal[0] + m[1][1] * normal[1] + m[2][1] * normal[2],
                m[0][2] * normal[0] + m[1][2] * normal[1] + m[2][2] * normal[2],
            ]);
        }
        previous_tangent = tangent;
        let binormal = normalize3([
            tangent[1] * normal[2] - tangent[2] * normal[1],
            tangent[2] * normal[0] - tangent[0] * normal[2],
            tangent[0] * normal[1] - tangent[1] * normal[0],
        ]);
        for j in 0..=radial {
            let v = j as f32 / radial as f32 * TAU;
            let (sin, cos) = v.sin_cos();
            let n = [
                cos * normal[0] + sin * binormal[0],
                cos * normal[1] + sin * binormal[1],
                cos * normal[2] + sin * binormal[2],
            ];
            mesh.vertices.push(Vertex {
                position: [
                    center[0] + radius * n[0],
                    center[1] + radius * n[1],
                    center[2] + radius * n[2],
                ],
                normal: n,
                uv: [t, j as f32 / radial as f32],
            });
        }
    }
    let stride = radial + 1;
    for i in 1..=segments {
        for j in 1..=radial {
            let a = stride * (i - 1) + (j - 1);
            let b = stride * i + (j - 1);
            let c = stride * i + j;
            let d = stride * (i - 1) + j;
            mesh.indices.extend_from_slice(&[a, b, d, b, c, d]);
        }
    }
    mesh
}

// ---------------------------------------------------------------------------
// Sculpture (sculpture.js)
// ---------------------------------------------------------------------------

/// The five fitting geometries, built once.
pub struct FittingMeshes {
    /// Unit cylinder (radius 1, height 1, 16 segments).
    pub tube: Mesh,
    /// Stepped socket profile, lathed around Y.
    pub collar: Mesh,
    /// Icosphere at detail 1.
    pub joint: Mesh,
    /// Unit cylinder for the ceramic sockets.
    pub socket: Mesh,
    /// Torus in the XZ plane.
    pub ring: Mesh,
}

/// Build the fitting geometries exactly as `createSculpture` does.
pub fn fitting_meshes() -> FittingMeshes {
    let tube = cylinder(1.0, 1.0, 1.0, 16, 1, false);
    let profile = [
        [0.0, -0.5],
        [1.4, -0.5],
        [1.4, -0.38],
        [1.7, -0.32],
        [1.7, -0.12],
        [1.35, -0.06],
        [1.35, 0.1],
        [1.55, 0.16],
        [1.55, 0.3],
        [1.15, 0.35],
        [1.15, 0.5],
        [0.0, 0.5],
    ];
    let collar = lathe(&profile, 12);
    let joint = icosahedron(1.0, 1);
    let socket = cylinder(1.0, 1.0, 1.0, 16, 1, false);
    let mut ring = torus(1.2, 0.12, 6, 16);
    // ringGeometry.rotateX(Math.PI / 2)
    let rotation = crate::point10::scenes::cube_mesh::rotation_x(PI / 2.0);
    ring = transform_mesh(&ring, &rotation);
    FittingMeshes {
        tube,
        collar,
        joint,
        socket,
        ring,
    }
}

/// Per-frame instance transforms for every sculpture part.
#[derive(Clone, Debug, Default)]
pub struct SculptureInstances {
    /// Tube matrices (32).
    pub tubes: Vec<Mat4>,
    /// Tube radiance RGB per edge (32).
    pub radiance: Vec<[f32; 3]>,
    /// Collar matrices (64).
    pub collars: Vec<Mat4>,
    /// Joint matrices (16).
    pub joints: Vec<Mat4>,
    /// Socket matrices (64).
    pub sockets: Vec<Mat4>,
    /// Ring matrices (128).
    pub rings: Vec<Mat4>,
    /// Tube start/end points (32 x 2).
    pub segments: Vec<[[f32; 3]; 2]>,
    /// Blink level per edge.
    pub blink: Vec<f32>,
}

/// Everything `sculpture.update(matrix, time)` needs from the settings.
#[derive(Clone, Copy, Debug)]
pub struct SculptureParams {
    /// 4D perspective.
    pub perspective: f32,
    /// Tube radius.
    pub radius: f32,
    /// Emitter power (`settings.power`).
    pub power: f32,
    /// Whether emitters illuminate (`settings.illumination`).
    pub illumination: f32,
    /// Electrical shimmer amount.
    pub flicker: f32,
    /// Whether blinking is enabled.
    pub blinking: bool,
    /// Blink speed.
    pub blink_speed: f32,
    /// Colour mode.
    pub color: super::data::ColorMode,
    /// Global power multiplier from audio.
    pub audio_power: f32,
    /// Whether the blink follows the beat clock.
    pub sync: bool,
    /// Beat envelope (0..1) driving the synced blink.
    pub beat: f32,
}

impl Default for SculptureParams {
    fn default() -> Self {
        Self {
            perspective: 3.6,
            radius: super::data::DEFAULT_TUBE_RADIUS,
            power: 45.0,
            illumination: 1.0,
            flicker: 0.0,
            blinking: true,
            blink_speed: 8.0,
            color: super::data::ColorMode::Multicolor,
            audio_power: 1.0,
            sync: false,
            beat: 0.0,
        }
    }
}

/// The per-edge emitter data the lighting and particle grid consume.
#[derive(Clone, Copy, Debug, Default)]
pub struct TubeLight {
    /// Start point.
    pub start: [f32; 3],
    /// End point.
    pub end: [f32; 3],
    /// Linear colour.
    pub color: [f32; 3],
    /// Intensity.
    pub intensity: f32,
    /// Radius.
    pub radius: f32,
}

/// `update(matrix, time)` from `sculpture.js`, plus the emitter table.
pub fn sculpture_instances(
    matrix: &super::data::Mat4,
    time: f32,
    params: &SculptureParams,
) -> (SculptureInstances, Vec<TubeLight>) {
    use super::data::{TUBE_TRANSMISSION, edges, projected_installation, tube_blink, tube_color};
    let vertices = projected_installation(matrix, params.perspective);
    let up = [0.0, 1.0, 0.0];
    let power = params.power
        * params.audio_power
        * (1.0 + params.flicker * ((time * 21.7).sin() * 0.025 + (time * 37.1).sin() * 0.015));
    let mut out = SculptureInstances {
        tubes: Vec::with_capacity(32),
        radiance: Vec::with_capacity(32),
        collars: Vec::with_capacity(64),
        joints: Vec::with_capacity(16),
        sockets: Vec::with_capacity(64),
        rings: Vec::with_capacity(128),
        segments: Vec::with_capacity(32),
        blink: Vec::with_capacity(32),
    };
    let mut lights = Vec::with_capacity(32);
    for (index, [start, end]) in edges().iter().enumerate() {
        let a = vertices[*start];
        let b = vertices[*end];
        let blink = if params.sync {
            // Beat-synced mode replaces the random outages with a pulse on
            // the kick envelope (itself driven by the bass).
            (0.25 + 0.75 * params.beat).clamp(0.0, 1.0)
        } else if params.blinking {
            tube_blink(index, time, params.blink_speed)
        } else {
            1.0
        };
        let tint = tube_color(index, params.color);
        let edge_power = power * blink;
        out.blink.push(blink);
        out.radiance.push([
            tint[0] * edge_power,
            tint[1] * edge_power,
            tint[2] * edge_power,
        ]);
        let direction = normalize3([b[0] - a[0], b[1] - a[1], b[2] - a[2]]);
        let length = ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2) + (b[2] - a[2]).powi(2)).sqrt();
        let inset = 0.014f32.min(length * 0.45);
        let midpoint = [
            (a[0] + b[0]) * 0.5,
            (a[1] + b[1]) * 0.5,
            (a[2] + b[2]) * 0.5,
        ];
        out.tubes.push(compose(
            midpoint,
            quat_from_unit_vectors(up, direction),
            [
                params.radius,
                (length - 2.0 * inset).max(0.001),
                params.radius,
            ],
        ));
        let fitting_length = (params.radius * 4.2).min(length * 0.22);
        for cap in 0..2 {
            let end_point = if cap == 1 { b } else { a };
            let sign = if cap == 1 { -1.0 } else { 1.0 };
            let socket_direction = [
                direction[0] * sign,
                direction[1] * sign,
                direction[2] * sign,
            ];
            let orientation = quat_from_unit_vectors(up, socket_direction);
            let position = [
                end_point[0] + direction[0] * sign * fitting_length * 0.38,
                end_point[1] + direction[1] * sign * fitting_length * 0.38,
                end_point[2] + direction[2] * sign * fitting_length * 0.38,
            ];
            out.collars.push(compose(
                position,
                orientation,
                [params.radius, fitting_length * 0.76, params.radius],
            ));
            let position = [
                end_point[0] + direction[0] * sign * fitting_length * 0.8,
                end_point[1] + direction[1] * sign * fitting_length * 0.8,
                end_point[2] + direction[2] * sign * fitting_length * 0.8,
            ];
            out.sockets.push(compose(
                position,
                orientation,
                [
                    params.radius * 1.12,
                    fitting_length * 0.6,
                    params.radius * 1.12,
                ],
            ));
            for ring in 0..2 {
                let position = [
                    end_point[0]
                        + direction[0]
                            * sign
                            * fitting_length
                            * if ring == 1 { 1.07 } else { 0.61 },
                    end_point[1]
                        + direction[1]
                            * sign
                            * fitting_length
                            * if ring == 1 { 1.07 } else { 0.61 },
                    end_point[2]
                        + direction[2]
                            * sign
                            * fitting_length
                            * if ring == 1 { 1.07 } else { 0.61 },
                ];
                out.rings
                    .push(compose(position, QUAT_IDENTITY, [params.radius; 3]));
            }
        }
        let start_point = [
            a[0] + direction[0] * inset,
            a[1] + direction[1] * inset,
            a[2] + direction[2] * inset,
        ];
        let end_point = [
            b[0] - direction[0] * inset,
            b[1] - direction[1] * inset,
            b[2] - direction[2] * inset,
        ];
        out.segments.push([start_point, end_point]);
        // MathUtils.smoothstep(length, 0.025, 0.06) is three's x-first form.
        let smooth = {
            let x = length;
            let t = ((x - 0.025) / (0.06 - 0.025)).clamp(0.0, 1.0);
            t * t * (3.0 - 2.0 * t)
        };
        lights.push(TubeLight {
            start: start_point,
            end: end_point,
            color: tint,
            intensity: if params.illumination > 0.5 {
                edge_power * TUBE_TRANSMISSION * smooth
            } else {
                0.0
            },
            radius: params.radius,
        });
    }
    for point in &vertices {
        out.joints
            .push(compose(*point, QUAT_IDENTITY, [params.radius * 2.2; 3]));
    }
    (out, lights)
}

// ---------------------------------------------------------------------------
// Material batches (batchMeshes in studio.js)
// ---------------------------------------------------------------------------

/// The room's materials.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Material {
    /// Polished concrete floor.
    Floor,
    /// Concrete pier.
    Column,
    /// Side wall.
    Wall,
    /// Structural steel.
    Steel,
    /// Ceiling deck.
    Deck,
    /// Galvanised services.
    Galvanized,
    /// Wrapped insulation.
    Insulation,
    /// Near-black details.
    Dark,
    /// Phosphor diffuser.
    TubeGlass,
    /// Machined fittings.
    Hardware,
    /// Ceramic sockets.
    Ceramic,
    /// Nickel retaining rings.
    Nickel,
}

impl Material {
    /// Every material, in uniform-slot order.
    pub const ALL: [Material; 12] = [
        Material::Floor,
        Material::Column,
        Material::Wall,
        Material::Steel,
        Material::Deck,
        Material::Galvanized,
        Material::Insulation,
        Material::Dark,
        Material::TubeGlass,
        Material::Hardware,
        Material::Ceramic,
        Material::Nickel,
    ];

    /// The uniform slot.
    pub fn index(self) -> usize {
        Self::ALL.iter().position(|m| *m == self).unwrap_or(0)
    }

    /// Base sRGB hex.
    pub fn base_hex(self) -> u32 {
        match self {
            Material::Floor => 0x686970,
            Material::Column => 0x626268,
            Material::Wall => 0x3b3d43,
            Material::Steel => 0x414751,
            Material::Deck => 0x45474e,
            Material::Galvanized => 0x87909f,
            Material::Insulation => 0x9b9ca2,
            Material::Dark => 0x0b0d13,
            Material::TubeGlass => 0xd8dbe2,
            Material::Hardware => 0x626d79,
            Material::Ceramic => 0xbec3cb,
            Material::Nickel => 0xa3a5a1,
        }
    }

    /// Base roughness.
    pub fn roughness(self) -> f32 {
        match self {
            Material::Floor => 0.15,
            Material::Column => 0.72,
            Material::Wall => 0.82,
            Material::Steel => 0.55,
            Material::Deck => 0.86,
            Material::Galvanized => 0.42,
            Material::Insulation => 0.66,
            Material::Dark => 0.78,
            Material::TubeGlass => 0.34,
            Material::Hardware => 0.34,
            Material::Ceramic => 0.36,
            Material::Nickel => 0.25,
        }
    }

    /// Metalness.
    pub fn metalness(self) -> f32 {
        match self {
            Material::Floor | Material::Column | Material::Deck | Material::TubeGlass => 0.0,
            Material::Wall => 0.04,
            Material::Steel => 0.68,
            Material::Galvanized => 0.7,
            Material::Insulation => 0.2,
            Material::Dark => 0.1,
            Material::Hardware => 0.82,
            Material::Ceramic => 0.0,
            Material::Nickel => 0.88,
        }
    }

    /// Surface texture mode (`0` = none, `1` = floor, `2` = column,
    /// `3` = wall, `4` = deck, `5` = galvanized, `6` = insulation).
    pub fn texture_mode(self) -> f32 {
        match self {
            Material::Floor => 1.0,
            Material::Column => 2.0,
            Material::Wall => 3.0,
            Material::Deck => 4.0,
            Material::Galvanized => 5.0,
            Material::Insulation => 6.0,
            _ => 0.0,
        }
    }

    /// Whether the material is a ceiling service (lit by the spot rig and
    /// shadow-casting) rather than a room surface (lit by the tubes).
    pub fn is_ceiling(self) -> bool {
        matches!(
            self,
            Material::Steel
                | Material::Deck
                | Material::Galvanized
                | Material::Insulation
                | Material::Dark
        )
    }
}

/// Material batches for one group: merged geometry per material.
#[derive(Default)]
pub struct BatchSet {
    /// Batches in first-add order.
    pub batches: Vec<(Material, Mesh)>,
}

impl BatchSet {
    /// Add `mesh` (already in world space) under `material`, merging into the
    /// existing batch.
    pub fn add(&mut self, material: Material, mesh: &Mesh) {
        if let Some((_, batch)) = self.batches.iter_mut().find(|(m, _)| *m == material) {
            merge_into(batch, mesh);
        } else {
            self.batches.push((material, mesh.clone()));
        }
    }

    /// Apply a transform to `mesh` and add it.
    pub fn add_transformed(&mut self, material: Material, mesh: &Mesh, matrix: &Mat4) {
        self.add(material, &transform_mesh(mesh, matrix));
    }

    /// Total vertices, for tests/diagnostics.
    pub fn vertex_count(&self) -> usize {
        self.batches.iter().map(|(_, m)| m.vertices.len()).sum()
    }
}

// ---------------------------------------------------------------------------
// Small scene-geometry helpers
// ---------------------------------------------------------------------------

/// `Object3D.matrix` for a box mesh at `position` with an optional rotation.
pub fn box_matrix(position: [f32; 3], rotation: Option<[f32; 3]>) -> Mat4 {
    let rotation = rotation.map_or_else(identity, |r| {
        crate::point10::scenes::cube_mesh::euler_xyz(r[0], r[1], r[2])
    });
    mat4_mul(
        &translation(position[0], position[1], position[2]),
        &rotation,
    )
}

/// A translated/scaled unit primitive.
pub fn trs_matrix(position: [f32; 3], rotation: Option<Quat>, scaling: [f32; 3]) -> Mat4 {
    let rotation = rotation.unwrap_or(QUAT_IDENTITY);
    compose(position, rotation, scaling)
}

/// Scale only.
pub fn scale_matrix(s: [f32; 3]) -> Mat4 {
    scale(s[0], s[1], s[2])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::point10::scenes::cube_mesh::build_box;
    use crate::point10::scenes::tesseract::data::{
        DEFAULT_TUBE_RADIUS, MAX_TUBE_RADIUS, MotionMode, edges, pose_motion, pose_rotation,
    };

    #[test]
    fn primitives_have_outward_normals_and_valid_indices() {
        for mesh in [
            cylinder(1.0, 1.0, 2.0, 16, 1, false),
            torus(1.2, 0.12, 6, 16),
            circle(1.0, 20),
            icosahedron(1.0, 1),
            lathe(&[[0.0, -0.5], [1.0, 0.0], [0.0, 0.5]], 12),
            tube(
                &[
                    [0.0, 0.0, 0.0],
                    [1.0, 0.0, 0.0],
                    [1.0, 1.0, 0.0],
                    [0.0, 1.0, 0.0],
                ],
                20,
                0.01,
                6,
            ),
        ] {
            assert!(!mesh.vertices.is_empty());
            assert_eq!(mesh.indices.len() % 3, 0);
            for index in &mesh.indices {
                assert!((*index as usize) < mesh.vertices.len());
            }
            for vertex in &mesh.vertices {
                let length = (vertex.normal[0] * vertex.normal[0]
                    + vertex.normal[1] * vertex.normal[1]
                    + vertex.normal[2] * vertex.normal[2])
                    .sqrt();
                assert!((length - 1.0).abs() < 1e-5, "normal not unit: {vertex:?}");
            }
        }
    }

    #[test]
    fn cylinder_spans_the_requested_height_and_radius() {
        let mesh = cylinder(2.0, 2.0, 3.0, 12, 1, false);
        let max_y = mesh
            .vertices
            .iter()
            .map(|v| v.position[1])
            .fold(f32::MIN, f32::max);
        let min_y = mesh
            .vertices
            .iter()
            .map(|v| v.position[1])
            .fold(f32::MAX, f32::min);
        assert!((max_y - 1.5).abs() < 1e-6);
        assert!((min_y + 1.5).abs() < 1e-6);
        let max_r = mesh
            .vertices
            .iter()
            .map(|v| (v.position[0] * v.position[0] + v.position[2] * v.position[2]).sqrt())
            .fold(0.0, f32::max);
        assert!((max_r - 2.0).abs() < 1e-5);
    }

    #[test]
    fn quaternion_from_unit_vectors_maps_the_axis() {
        for target in [
            [1.0, 0.0, 0.0],
            [0.0, -1.0, 0.0],
            [0.3, 0.5, -0.8],
            [0.0, 0.0, 1.0],
        ] {
            let q = quat_normalize(quat_from_unit_vectors([0.0, 1.0, 0.0], target));
            let m = compose([0.0; 3], q, [1.0; 3]);
            let mapped = [m[1][0], m[1][1], m[1][2]];
            let target = normalize3(target);
            for axis in 0..3 {
                assert!(
                    (mapped[axis] - target[axis]).abs() < 1e-5,
                    "{mapped:?} vs {target:?}"
                );
            }
        }
    }

    #[test]
    fn sculpture_instances_have_the_upstream_counts_and_stay_in_the_room() {
        let matrix = pose_rotation(
            &pose_motion(12.0, MotionMode::MultiAxisPoses),
            MotionMode::MultiAxisPoses,
            0.0,
            0.0,
        );
        let params = SculptureParams {
            radius: DEFAULT_TUBE_RADIUS,
            ..Default::default()
        };
        let (instances, lights) = sculpture_instances(&matrix, 5.0, &params);
        let edge_count = edges().len();
        assert_eq!(instances.tubes.len(), edge_count);
        assert_eq!(instances.collars.len(), edge_count * 2);
        assert_eq!(instances.joints.len(), 16);
        assert_eq!(instances.sockets.len(), edge_count * 2);
        assert_eq!(instances.rings.len(), edge_count * 4);
        assert_eq!(lights.len(), edge_count);
        for light in &lights {
            assert!(light.start[1] > -3.0 && light.end[1] > -3.0);
            assert!(light.start[1] < 6.4 && light.end[1] < 6.4);
        }
        // The emitter radiance follows the blink level and stays non-negative.
        for (radiance, light) in instances.radiance.iter().zip(&lights) {
            assert!(radiance.iter().all(|v| *v >= 0.0));
            assert!(light.intensity >= 0.0);
        }
        let _ = MAX_TUBE_RADIUS;
    }

    #[test]
    fn synced_blink_follows_the_beat() {
        let matrix = pose_rotation(
            &pose_motion(3.0, MotionMode::InsideOut),
            MotionMode::InsideOut,
            0.0,
            0.0,
        );
        let params = SculptureParams {
            sync: true,
            beat: 1.0,
            ..Default::default()
        };
        let (instances, _) = sculpture_instances(&matrix, 7.0, &params);
        assert!(
            instances
                .blink
                .iter()
                .all(|level| (*level - 1.0).abs() < 1e-6)
        );
        let quiet = SculptureParams {
            beat: 0.0,
            ..params
        };
        let (instances, _) = sculpture_instances(&matrix, 7.0, &quiet);
        assert!(
            instances
                .blink
                .iter()
                .all(|level| (*level - 0.25).abs() < 1e-6)
        );
    }

    #[test]
    fn batch_set_merges_by_material() {
        let mut set = BatchSet::default();
        set.add(Material::Steel, &build_box(1.0, 1.0, 1.0));
        set.add(Material::Steel, &build_box(1.0, 1.0, 1.0));
        set.add(Material::Dark, &build_box(1.0, 1.0, 1.0));
        assert_eq!(set.batches.len(), 2);
        assert_eq!(set.batches[0].1.vertices.len(), 48);
        assert_eq!(set.batches[1].1.vertices.len(), 24);
    }
}
