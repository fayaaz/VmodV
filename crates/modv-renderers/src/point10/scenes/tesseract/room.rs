//! The industrial room from `08/studio.js`, `08/ceiling.js`,
//! `08/ceiling-lights.js` and `08/column-shadows.js`.
//!
//! Geometry is built in world space and merged per material exactly like the
//! upstream `batchMeshes` helper. The ceiling bays are merged once and drawn
//! instanced at [`ceiling_bay_offsets`](super::data::ceiling_bay_offsets),
//! matching `batchMeshes(ceilingParts, CEILING_BAY_OFFSETS)`.

#![allow(clippy::too_many_arguments)]

use super::data::{
    CEILING_BAY_DEPTH, CEILING_Y, ENVIRONMENT_HALF_SIZE, FLOOR_Y, ROOM_BACK_Z, ROOM_HALF_WIDTH,
    ceiling_bay_offsets,
};
use super::mesh::{
    BatchSet, Material, QUAT_IDENTITY, Quat, circle, compose, cylinder, normalize3,
    recompute_normals, torus, tube,
};
use crate::point10::scenes::cube_mesh::{Mesh, build_box};

/// The complete room geometry, split into the static group and the repeated
/// ceiling bay.
pub struct RoomGeometry {
    /// Floor, deck, columns and walls.
    pub main: BatchSet,
    /// One ceiling bay, drawn at every bay offset.
    pub ceiling: BatchSet,
    /// Bay translations.
    pub bay_offsets: Vec<[f32; 3]>,
}

/// Add a mesh under a material with a translation (and optional quaternion).
fn add(
    set: &mut BatchSet,
    material: Material,
    mesh: &Mesh,
    position: [f32; 3],
    rotation: Option<Quat>,
) {
    let matrix = compose(position, rotation.unwrap_or(QUAT_IDENTITY), [1.0; 3]);
    set.add_transformed(material, mesh, &matrix);
}

/// `box(size, position, material)`.
fn add_box(set: &mut BatchSet, size: [f32; 3], position: [f32; 3], material: Material) {
    add(
        set,
        material,
        &build_box(size[0], size[1], size[2]),
        position,
        None,
    );
}

/// Box with an Euler rotation.
fn add_box_rotated(
    set: &mut BatchSet,
    size: [f32; 3],
    position: [f32; 3],
    rotation: [f32; 3],
    material: Material,
) {
    let m = crate::point10::scenes::cube_mesh::euler_xyz(rotation[0], rotation[1], rotation[2]);
    let matrix = crate::point10::scenes::cube_mesh::mat4_mul(
        &crate::point10::scenes::cube_mesh::translation(position[0], position[1], position[2]),
        &m,
    );
    set.add_transformed(material, &build_box(size[0], size[1], size[2]), &matrix);
}

/// `pipe(start, end, radius, material, wrapped, open)`.
fn add_pipe(
    set: &mut BatchSet,
    start: [f32; 3],
    end: [f32; 3],
    radius: f32,
    material: Material,
    wrapped: bool,
    open: bool,
) {
    let direction = [end[0] - start[0], end[1] - start[1], end[2] - start[2]];
    let length =
        (direction[0] * direction[0] + direction[1] * direction[1] + direction[2] * direction[2])
            .sqrt();
    if length < 1e-6 {
        return;
    }
    let height_segments = if wrapped {
        (length / 0.16).ceil() as u32
    } else {
        1
    };
    let mut mesh = cylinder(
        radius,
        radius,
        length,
        if wrapped { 20 } else { 12 },
        height_segments,
        open,
    );
    if wrapped {
        // The wrapped duct's cloth ripple: radial displacement varying with
        // height and angle, then averaged normals.
        for vertex in &mut mesh.vertices {
            let angle = vertex.position[2].atan2(vertex.position[0]);
            let y = vertex.position[1];
            let ripple = 1.0
                + 0.018 * (y * 27.0 + angle * 2.0).sin()
                + 0.012 * (y * 49.0 - angle * 3.0).sin();
            vertex.position[0] *= ripple;
            vertex.position[2] *= ripple;
        }
        recompute_normals(&mut mesh);
    }
    let midpoint = [
        (start[0] + end[0]) * 0.5,
        (start[1] + end[1]) * 0.5,
        (start[2] + end[2]) * 0.5,
    ];
    let orientation = super::mesh::quat_from_unit_vectors(
        [0.0, 1.0, 0.0],
        normalize3([direction[0], direction[1], direction[2]]),
    );
    add(set, material, &mesh, midpoint, Some(orientation));
}

/// `bolt(position, axis = [0,-1,0], radius = 0.018)`.
fn add_bolt(set: &mut BatchSet, position: [f32; 3], axis: [f32; 3], radius: f32) {
    let mesh = cylinder(radius, radius, 0.018, 6, 1, false);
    let orientation = super::mesh::quat_from_unit_vectors([0.0, 1.0, 0.0], normalize3(axis));
    add(
        set,
        Material::Galvanized,
        &mesh,
        position,
        Some(orientation),
    );
}

/// `ring(position, axis, radius, tube = 0.012, material = galvanized)`.
fn add_ring(
    set: &mut BatchSet,
    position: [f32; 3],
    axis: [f32; 3],
    radius: f32,
    tube_radius: f32,
    material: Material,
) {
    let mesh = torus(radius, tube_radius, 6, 24);
    let orientation = super::mesh::quat_from_unit_vectors([0.0, 0.0, 1.0], normalize3(axis));
    add(set, material, &mesh, position, Some(orientation));
}

/// `cable(points, radius = 0.012)`.
fn add_cable(set: &mut BatchSet, points: &[[f32; 3]], radius: f32) {
    let mesh = tube(points, 20, radius, 6);
    add(set, Material::Dark, &mesh, [0.0; 3], None);
}

/// Build the complete room.
pub fn build_room() -> RoomGeometry {
    let mut main = BatchSet::default();
    let span = ENVIRONMENT_HALF_SIZE * 2.0;

    // Floor slab and ceiling deck.
    add_box(
        &mut main,
        [span, 0.16, span],
        [0.0, FLOOR_Y - 0.08, 0.0],
        Material::Floor,
    );
    add_box(
        &mut main,
        [span, 0.2, span],
        [0.0, CEILING_Y + 0.1, 0.0],
        Material::Deck,
    );

    // Side walls.
    add_box(
        &mut main,
        [0.18, 12.0, 26.0],
        [-ROOM_HALF_WIDTH, 3.0, 4.0],
        Material::Wall,
    );
    add_box(
        &mut main,
        [0.18, 12.0, 26.0],
        [ROOM_HALF_WIDTH, 3.0, 4.0],
        Material::Wall,
    );

    // One ceiling bay, instanced across the orbit.
    let mut ceiling = BatchSet::default();
    build_ceiling(&mut ceiling);

    RoomGeometry {
        main,
        ceiling,
        bay_offsets: ceiling_bay_offsets(),
    }
}

/// `buildCeiling(add, materials, { includeDeck: false })`. The deck itself is
/// added to the static group by [`build_room`].
fn build_ceiling(set: &mut BatchSet) {
    let width = ROOM_HALF_WIDTH * 2.0;
    let depth = CEILING_BAY_DEPTH;
    let center_z = ROOM_BACK_Z + depth / 2.0;
    let deck = CEILING_Y;

    // Formwork joints and tie marks flush with the soffit.
    for x in [-6.0, -2.0, 2.0, 6.0] {
        add_box(
            set,
            [0.012, 0.004, depth],
            [x, deck - 0.002, center_z],
            Material::Dark,
        );
    }
    for z in [-6.0, 0.0, 6.0, 12.0] {
        add_box(
            set,
            [width, 0.004, 0.012],
            [0.0, deck - 0.002, z],
            Material::Dark,
        );
    }

    // Deep I-beams with separate webs and flanges.
    for x in [-8.0, -4.0, 0.0, 4.0, 8.0] {
        add_box(
            set,
            [0.11, 0.36, depth],
            [x, deck - 0.18, center_z],
            Material::Steel,
        );
        for y in [deck - 0.04, deck - 0.37] {
            add_box(set, [0.4, 0.055, depth], [x, y, center_z], Material::Steel);
        }
    }
    for z in [-7.6, -3.7, 0.2, 4.1, 8.0, 11.9, 15.8] {
        add_box(
            set,
            [width, 0.29, 0.1],
            [0.0, deck - 0.2, z],
            Material::Steel,
        );
        add_box(
            set,
            [width, 0.045, 0.31],
            [0.0, deck - 0.365, z],
            Material::Steel,
        );
        for x in [-8.0, -4.0, 0.0, 4.0, 8.0] {
            for side in [-1.0f32, 1.0] {
                add_box(
                    set,
                    [0.15, 0.27, 0.025],
                    [x + side * 0.12, deck - 0.19, z],
                    Material::Steel,
                );
            }
            add_box(
                set,
                [0.36, 0.025, 0.48],
                [x, deck - 0.411, z],
                Material::Steel,
            );
            for dx in [-0.12, 0.12] {
                for dz in [-0.16, 0.16] {
                    add_bolt(set, [x + dx, deck - 0.435, z + dz], [0.0, -1.0, 0.0], 0.018);
                }
            }
        }
    }

    // Large wrapped ducts with metal bands, and smaller longitudinal branches.
    let duct_y = deck - 0.74;
    for z in [-5.4, -1.0, 3.4, 7.8, 12.2] {
        add_pipe(
            set,
            [-width / 2.0, duct_y, z],
            [width / 2.0, duct_y, z],
            0.25,
            Material::Insulation,
            true,
            false,
        );
        let mut x = -8.5f32;
        while x < 9.0 {
            add_pipe(
                set,
                [x - 0.022, duct_y, z],
                [x + 0.022, duct_y, z],
                0.258,
                Material::Galvanized,
                false,
                false,
            );
            x += 1.35;
        }
        for x in [-7.0, -2.2, 2.6, 7.4] {
            for side in [-1.0f32, 1.0] {
                add_pipe(
                    set,
                    [x, deck - 0.15, z + side * 0.3],
                    [x, duct_y - 0.29, z + side * 0.3],
                    0.012,
                    Material::Steel,
                    false,
                    false,
                );
            }
            add_box(
                set,
                [0.055, 0.045, 0.68],
                [x, duct_y - 0.29, z],
                Material::Galvanized,
            );
        }
    }
    for x in [-4.5, 2.8] {
        add_pipe(
            set,
            [x, deck - 0.69, ROOM_BACK_Z],
            [x, deck - 0.69, ROOM_BACK_Z + depth],
            0.19,
            Material::Insulation,
            true,
            false,
        );
        let mut z = -7.8f32;
        while z < 16.0 {
            add_pipe(
                set,
                [x, deck - 0.69, z - 0.022],
                [x, deck - 0.69, z + 0.022],
                0.199,
                Material::Galvanized,
                false,
                false,
            );
            z += 1.5;
        }
    }

    // Sheet-metal supply trunks: flanged sections, access panels, hangers.
    for x in [-6.2, 6.2] {
        let y = deck - 0.63;
        add_box(
            set,
            [0.76, 0.32, depth],
            [x, y, center_z],
            Material::Galvanized,
        );
        let mut z = -8.0f32;
        while z < 16.0 {
            for side in [-1.0f32, 1.0] {
                add_box(
                    set,
                    [0.045, 0.39, 0.045],
                    [x + side * 0.4, y, z],
                    Material::Steel,
                );
                add_box(
                    set,
                    [0.84, 0.035, 0.045],
                    [x, y + side * 0.185, z],
                    Material::Galvanized,
                );
                for dy in [-0.13, 0.13] {
                    add_bolt(
                        set,
                        [x + side * 0.4, y + dy, z + 0.035],
                        [0.0, 0.0, 1.0],
                        0.018,
                    );
                }
            }
            z += 1.65;
        }
        for z in [-6.5, -2.0, 2.5, 7.0, 11.5] {
            add_box(set, [0.5, 0.018, 0.56], [x, y - 0.17, z], Material::Steel);
            for dx in [-0.21, 0.21] {
                for dz in [-0.23, 0.23] {
                    add_bolt(set, [x + dx, y - 0.19, z + dz], [0.0, -1.0, 0.0], 0.012);
                }
            }
            for side in [-1.0f32, 1.0] {
                add_pipe(
                    set,
                    [x + side * 0.49, deck - 0.12, z + 0.48],
                    [x + side * 0.49, y - 0.23, z + 0.48],
                    0.012,
                    Material::Steel,
                    false,
                    false,
                );
                add_bolt(
                    set,
                    [x + side * 0.49, y - 0.255, z + 0.48],
                    [0.0, -1.0, 0.0],
                    0.018,
                );
            }
            add_box(
                set,
                [1.08, 0.035, 0.075],
                [x, y - 0.235, z + 0.48],
                Material::Galvanized,
            );
        }
        // Downward-facing diffuser boxes with inset throats and louvers.
        for z in [-3.0, 5.8, 13.0] {
            add_box(
                set,
                [0.56, 0.18, 0.62],
                [x, deck - 0.87, z],
                Material::Galvanized,
            );
            add_box(
                set,
                [0.68, 0.025, 0.74],
                [x, deck - 0.973, z],
                Material::Dark,
            );
            for side in [-1.0f32, 1.0] {
                add_box(
                    set,
                    [0.055, 0.065, 0.85],
                    [x + side * 0.38, deck - 0.99, z],
                    Material::Galvanized,
                );
                add_box(
                    set,
                    [0.81, 0.065, 0.055],
                    [x, deck - 0.99, z + side * 0.4],
                    Material::Galvanized,
                );
            }
            for i in -3..=3 {
                add_box_rotated(
                    set,
                    [0.69, 0.014, 0.07],
                    [x, deck - 0.999, z + i as f32 * 0.1],
                    [0.38, 0.0, 0.0],
                    Material::Galvanized,
                );
            }
        }
    }

    // Open branch mouths: inset dark interiors with rolled rims.
    for [x, z] in [[-3.1, -5.4], [4.7, -1.0], [-1.5, 3.4], [5.3, 7.8]] {
        let end = z + 0.75;
        add_pipe(
            set,
            [x, duct_y, z],
            [x, duct_y, end],
            0.17,
            Material::Insulation,
            false,
            true,
        );
        add(
            set,
            Material::Dark,
            &circle(0.164, 20),
            [x, duct_y, end - 0.07],
            None,
        );
        add(
            set,
            Material::Galvanized,
            &torus(0.17, 0.018, 6, 20),
            [x, duct_y, end],
            None,
        );
        add_ring(
            set,
            [x, duct_y, end],
            [0.0, 0.0, 1.0],
            0.205,
            0.012,
            Material::Galvanized,
        );
        for i in 0..6 {
            let a = i as f32 * std::f32::consts::PI / 3.0;
            add_bolt(
                set,
                [x + a.cos() * 0.205, duct_y + a.sin() * 0.205, end + 0.012],
                [0.0, 0.0, 1.0],
                0.012,
            );
        }
        for dy in [-0.1, 0.0, 0.1] {
            add_box(
                set,
                [
                    (0.16f32 * 0.16 - dy * dy).max(0.0).sqrt() * 2.0,
                    0.018,
                    0.025,
                ],
                [x, duct_y + dy, end - 0.012],
                Material::Galvanized,
            );
        }
    }

    // Low suspended grid of narrow double rails on steel rods.
    let grid_y = deck - 1.04;
    let grid_x = [-8.0, -5.4, -2.8, -0.2, 2.4, 5.0, 7.6];
    let grid_z = [-7.8, -5.2, -2.6, 0.0, 2.6, 5.2, 7.8, 10.4, 13.0];
    for x in grid_x {
        for side in [-1.0f32, 1.0] {
            add_box(
                set,
                [0.025, 0.045, depth],
                [x + side * 0.045, grid_y, center_z],
                Material::Galvanized,
            );
        }
    }
    for z in grid_z {
        for side in [-1.0f32, 1.0] {
            add_box(
                set,
                [width, 0.045, 0.025],
                [0.0, grid_y - 0.025, z + side * 0.045],
                Material::Galvanized,
            );
        }
    }
    for (i, x) in grid_x.iter().enumerate() {
        for (j, z) in grid_z.iter().enumerate() {
            if (i + j) % 2 == 0 {
                add_pipe(
                    set,
                    [*x, deck - 0.12, *z],
                    [*x, grid_y + 0.02, *z],
                    0.012,
                    Material::Steel,
                    false,
                    false,
                );
                add_box(
                    set,
                    [0.16, 0.035, 0.16],
                    [*x, grid_y + 0.035, *z],
                    Material::Steel,
                );
            }
        }
    }

    // Ladder trays, dark cable bundles and thin service pipes above the grid.
    for x in [-1.1, 5.8] {
        for side in [-1.0f32, 1.0] {
            add_box(
                set,
                [0.03, 0.085, depth],
                [x + side * 0.22, grid_y + 0.13, center_z],
                Material::Steel,
            );
        }
        let mut z = -8.2f32;
        while z < 16.0 {
            add_box(
                set,
                [0.45, 0.025, 0.026],
                [x, grid_y + 0.1, z],
                Material::Galvanized,
            );
            z += 0.37;
        }
        for cable_index in 0..4 {
            let cx = x - 0.13 + cable_index as f32 * 0.085;
            add_pipe(
                set,
                [cx, grid_y + 0.15, ROOM_BACK_Z],
                [cx, grid_y + 0.15, ROOM_BACK_Z + depth],
                0.018,
                Material::Dark,
                false,
                false,
            );
        }
    }
    for z in [-4.0, 4.8, 11.0] {
        for side in [-1.0f32, 1.0] {
            add_box(
                set,
                [6.9, 0.075, 0.03],
                [2.35, grid_y + 0.13, z + side * 0.22],
                Material::Steel,
            );
        }
        let mut x = -1.05f32;
        while x < 5.8 {
            add_box(
                set,
                [0.026, 0.025, 0.45],
                [x, grid_y + 0.1, z],
                Material::Galvanized,
            );
            x += 0.37;
        }
        for i in 0..4 {
            let dz = (i as f32 - 1.5) * 0.07;
            add_cable(
                set,
                &[
                    [-1.1 + dz, grid_y + 0.19, z - 1.0],
                    [-1.1 + dz, grid_y + 0.19, z - 0.25],
                    [-0.8, grid_y + 0.19, z + dz],
                    [5.45, grid_y + 0.19, z + dz],
                    [5.8 + dz, grid_y + 0.19, z + 0.25],
                    [5.8 + dz, grid_y + 0.19, z + 1.0],
                ],
                0.012,
            );
        }
        for x in [-1.75, 6.45] {
            add_box(
                set,
                [0.36, 0.18, 0.46],
                [x, grid_y + 0.2, z],
                Material::Galvanized,
            );
            add_box(
                set,
                [0.32, 0.025, 0.42],
                [x, grid_y + 0.095, z],
                Material::Steel,
            );
            for dx in [-0.12, 0.12] {
                for dz in [-0.17, 0.17] {
                    add_bolt(
                        set,
                        [x + dx, grid_y + 0.075, z + dz],
                        [0.0, -1.0, 0.0],
                        0.012,
                    );
                }
            }
            let direction = if x < 0.0 { 1.0 } else { -1.0 };
            for i in 0..3 {
                let dz = (i as f32 - 1.0) * 0.075;
                add_cable(
                    set,
                    &[
                        [x, grid_y + 0.19, z + dz],
                        [x + direction * 0.3, grid_y + 0.12, z + dz],
                        [x + direction * 0.65, grid_y + 0.2, z + dz],
                    ],
                    0.012,
                );
            }
        }
    }
    for z in [-6.8, -2.4, 2.0, 6.4, 10.8] {
        let y = deck - 0.98;
        add_pipe(
            set,
            [-width / 2.0, y, z],
            [width / 2.0, y, z],
            0.032,
            Material::Galvanized,
            false,
            false,
        );
        let mut x = -8.8f32;
        while x < 9.0 {
            add_pipe(
                set,
                [x - 0.035, y, z],
                [x + 0.035, y, z],
                0.048,
                Material::Steel,
                false,
                false,
            );
            x += 1.5;
        }
        for x in [-7.3, 3.9] {
            add_pipe(
                set,
                [x - 0.11, y, z],
                [x + 0.11, y, z],
                0.064,
                Material::Steel,
                false,
                false,
            );
            for side in [-1.0f32, 1.0] {
                add_ring(
                    set,
                    [x + side * 0.1, y, z],
                    [1.0, 0.0, 0.0],
                    0.069,
                    0.008,
                    Material::Galvanized,
                );
            }
            add_pipe(
                set,
                [x, y, z],
                [x, y + 0.14, z],
                0.018,
                Material::Galvanized,
                false,
                false,
            );
            add_ring(
                set,
                [x, y + 0.14, z],
                [0.0, 1.0, 0.0],
                0.1,
                0.012,
                Material::Steel,
            );
            for a in [
                0.0f32,
                std::f32::consts::PI / 3.0,
                2.0 * std::f32::consts::PI / 3.0,
            ] {
                add_pipe(
                    set,
                    [x - a.cos() * 0.09, y + 0.14, z - a.sin() * 0.09],
                    [x + a.cos() * 0.09, y + 0.14, z + a.sin() * 0.09],
                    0.007,
                    Material::Steel,
                    false,
                    false,
                );
            }
        }
        for x in [-6.5, -1.5, 3.5, 8.5] {
            add_pipe(
                set,
                [x, y, z],
                [x, grid_y - 0.055, z],
                0.018,
                Material::Galvanized,
                false,
                false,
            );
            add_box(
                set,
                [0.075, 0.025, 0.075],
                [x, grid_y - 0.065, z],
                Material::Galvanized,
            );
        }
    }
}

/// The wall mask: reveal the installation when a full orbit takes the camera
/// outside a side wall. The opposite wall remains, and interior views retain
/// both walls.
pub fn wall_visible(camera_x: f32, world_x: f32) -> bool {
    world_x * camera_x < 0.0 || camera_x.abs() < ROOM_HALF_WIDTH - 0.6
}

// ---------------------------------------------------------------------------
// Ceiling proxy lights (ceiling-lights.js)
// ---------------------------------------------------------------------------

/// One broad upward-facing proxy spot.
#[derive(Clone, Copy, Debug)]
pub struct CeilingSpot {
    /// World position.
    pub position: [f32; 3],
    /// Target position.
    pub target: [f32; 3],
    /// Linear colour.
    pub color: [f32; 3],
    /// Intensity.
    pub intensity: f32,
}

/// Emitter summary the ceiling spots read (`setEmitters` / `update`).
pub fn ceiling_spots(
    emitters: &[super::mesh::TubeLight],
    travel: f32,
    shadow_speed: f32,
) -> [CeilingSpot; 3] {
    let t = travel * shadow_speed;
    let mut out = [CeilingSpot {
        position: [0.0; 3],
        target: [0.0, CEILING_Y, 0.0],
        color: [1.0; 3],
        intensity: 0.0,
    }; 3];
    for (group, spot) in out.iter_mut().enumerate() {
        let mut center = [0.0f32; 3];
        let mut tint = [0.0f32; 3];
        let mut weight = 0.0;
        let mut energy = 0.0;
        let mut count: f32 = 0.0;
        let mut i = group;
        while i < emitters.len() {
            let source = &emitters[i];
            let mid = [
                (source.start[0] + source.end[0]) * 0.5,
                (source.start[1] + source.end[1]) * 0.5,
                (source.start[2] + source.end[2]) * 0.5,
            ];
            let w = source.intensity * (mid[1] + 1.0).max(0.1);
            for (axis, value) in center.iter_mut().enumerate() {
                *value += mid[axis] * w;
            }
            weight += w;
            energy += source.intensity;
            count += 1.0;
            for (axis, value) in tint.iter_mut().enumerate() {
                *value += source.color[axis] * source.intensity;
            }
            i += 3;
        }
        let weight = weight.max(0.001);
        for value in &mut center {
            *value /= weight;
        }
        let phase = group as f32 * std::f32::consts::TAU / 3.0;
        let position = [
            center[0] * 0.35 + (t * 0.8 + phase).sin() * 2.4,
            2.1 + (t * 0.51 + phase).sin() * 0.35,
            center[2] * 0.35 + (t * 0.65 + phase).cos() * 2.4,
        ];
        let target = [center[0] * 0.25, CEILING_Y, center[2] * 0.25];
        let energy = energy.max(0.001);
        *spot = CeilingSpot {
            position,
            target,
            color: [tint[0] / energy, tint[1] / energy, tint[2] / energy],
            intensity: (energy / count.max(1.0)) * 1.6,
        };
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn room_geometry_has_the_expected_groups() {
        let room = build_room();
        assert_eq!(room.bay_offsets.len(), 25);
        // Floor, deck, columns, walls and capitals merge into the static set.
        assert!(room.main.batches.len() >= 3);
        assert!(room.main.vertex_count() > 90);
        assert!(room.ceiling.batches.len() >= 4);
        assert!(room.ceiling.vertex_count() > 10_000);
        // Every bay instance is a full bay apart.
        let unique_x: std::collections::BTreeSet<i32> =
            room.bay_offsets.iter().map(|o| o[0] as i32).collect();
        assert_eq!(unique_x.len(), 5);
    }

    #[test]
    fn wall_mask_keeps_one_wall_when_outside() {
        // Inside the room both walls show.
        assert!(wall_visible(0.0, -9.5));
        assert!(wall_visible(0.0, 9.5));
        // Outside the +x wall that wall hides, the opposite one stays.
        assert!(!wall_visible(12.0, 9.5));
        assert!(wall_visible(12.0, -9.5));
        // ...and mirrored.
        assert!(!wall_visible(-12.0, -9.5));
        assert!(wall_visible(-12.0, 9.5));
    }

    #[test]
    fn ceiling_spots_follow_the_emitter_groups() {
        let mut emitters = Vec::new();
        for i in 0..32 {
            emitters.push(super::super::mesh::TubeLight {
                start: [0.0, 1.0, 0.0],
                end: [0.1, 1.0, 0.0],
                color: super::super::data::linear_color(if i % 2 == 0 {
                    0x0047ff
                } else {
                    0x21ff00
                }),
                intensity: 1.0 + i as f32 * 0.01,
                radius: 0.035,
            });
        }
        let spots = ceiling_spots(&emitters, 2.0, 2.0);
        for spot in spots {
            assert!(spot.intensity >= 0.0);
            assert!(spot.color.iter().all(|c| *c >= 0.0));
            assert!(spot.position[1].is_finite());
        }
    }
}
