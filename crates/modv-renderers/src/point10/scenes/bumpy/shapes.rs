//! The shape catalogue behind the metaball field's extra solids.
//!
//! Port of the reference's `modules/sdf.js` (MIT, Jaume Sanchez / thespite):
//! every shape's slider ranges and defaults, and [`fit_shape`], which scales a
//! shape down until it fits inside the volume instead of being cut flat by
//! the walls. The WGSL half of each shape lives in `shapes.wgsl` and dispatches
//! on the same index [`shape_index`] returns.

#![forbid(unsafe_code)]

/// A shape's size parameters, mirroring the reference's loose `params` object.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShapeParams {
    /// Overall size.
    pub size: f32,
    /// Tube/sheet thickness.
    pub thickness: f32,
    /// Cylinder height.
    pub height: f32,
    /// Edge rounding.
    pub rounding: f32,
    /// Moebius strip width.
    pub width: f32,
    /// Arc span in degrees.
    pub angle: f32,
    /// The isosurface offset (added by [`fit_shape`], not a slider).
    pub offset: f32,
}

impl ShapeParams {
    /// Everything zero; callers set the fields they care about.
    pub const ZERO: Self = Self {
        size: 0.0,
        thickness: 0.0,
        height: 0.0,
        rounding: 0.0,
        width: 0.0,
        angle: 0.0,
        offset: 0.0,
    };
}

impl Default for ShapeParams {
    fn default() -> Self {
        Self::ZERO
    }
}

/// One entry of the reference's `shapes` array.
pub struct ShapeDef {
    /// Registry name (`"sphere"`, `"torus knot"`, …).
    pub name: &'static str,
    /// Sliders this shape uses: `(control, min, max)`.
    pub ranges: &'static [(&'static str, f32, f32)],
    /// Defaults for the controls it uses.
    pub defaults: ShapeParams,
    /// Distance from the centre to the surface, in field units.
    pub reach: fn(&ShapeParams) -> f32,
}

const SQRT3: f32 = 1.732_050_8;
const ICOSA: f32 = 1.2584;

/// `rounded(inner, ratio, r)`.
fn rounded(inner: f32, ratio: f32, r: f32) -> f32 {
    (inner - r).max(0.0) * ratio + r.min(inner)
}

fn reach_sphere(p: &ShapeParams) -> f32 {
    p.size
}
fn reach_box(p: &ShapeParams) -> f32 {
    rounded(p.size, SQRT3, p.rounding)
}
fn reach_torus(p: &ShapeParams) -> f32 {
    p.size + p.thickness
}
fn reach_cylinder(p: &ShapeParams) -> f32 {
    p.size.hypot(p.height / 2.0)
}
fn reach_polyhedron(p: &ShapeParams) -> f32 {
    rounded(p.size, SQRT3, p.rounding)
}
fn reach_icosahedron(p: &ShapeParams) -> f32 {
    rounded(p.size, ICOSA, p.rounding)
}
fn reach_knot(p: &ShapeParams) -> f32 {
    p.size + p.offset + p.thickness
}
fn reach_mobius(p: &ShapeParams) -> f32 {
    p.size + p.offset + p.width + p.thickness
}
fn reach_suzanne(p: &ShapeParams) -> f32 {
    1.09 * (p.size + p.offset)
}
fn reach_sphube(p: &ShapeParams) -> f32 {
    p.size * (1.0 + (SQRT3 - 1.0) * (1.0 - (p.rounding / p.size).min(1.0)))
}
fn reach_goursat(p: &ShapeParams) -> f32 {
    1.74 * (p.size + p.offset)
}
fn reach_gyroid(p: &ShapeParams) -> f32 {
    p.size + p.offset
}
fn reach_tetrahedron(p: &ShapeParams) -> f32 {
    rounded(p.size / SQRT3, 3.0, p.rounding)
}
fn reach_arc(p: &ShapeParams) -> f32 {
    p.size + p.offset + p.thickness
}
fn reach_spike_ball(p: &ShapeParams) -> f32 {
    p.size + p.offset + p.thickness
}
fn reach_pretzel(p: &ShapeParams) -> f32 {
    p.size + p.offset
}
fn reach_star(p: &ShapeParams) -> f32 {
    1.05 * (p.size + p.offset)
}
fn reach_stella(p: &ShapeParams) -> f32 {
    rounded(p.size / 3.0, 3.0, p.rounding)
}

const fn params(
    size: f32,
    thickness: f32,
    height: f32,
    rounding: f32,
    width: f32,
    angle: f32,
) -> ShapeParams {
    ShapeParams {
        size,
        thickness,
        height,
        rounding,
        width,
        angle,
        offset: 0.0,
    }
}

/// The reference's shape list, in its order (`0` is "no shape").
pub static SHAPES: &[ShapeDef] = &[
    ShapeDef {
        name: "sphere",
        ranges: &[("size", 0.15, 0.3)],
        defaults: params(0.25, 0.0, 0.0, 0.0, 0.0, 0.0),
        reach: reach_sphere,
    },
    ShapeDef {
        name: "box",
        ranges: &[("size", 0.12, 0.25), ("rounding", 0.0, 0.12)],
        defaults: params(0.2, 0.0, 0.0, 0.03, 0.0, 0.0),
        reach: reach_box,
    },
    ShapeDef {
        name: "torus",
        ranges: &[("size", 0.18, 0.32), ("thickness", 0.03, 0.1)],
        defaults: params(0.26, 0.08, 0.0, 0.0, 0.0, 0.0),
        reach: reach_torus,
    },
    ShapeDef {
        name: "cylinder",
        ranges: &[
            ("size", 0.1, 0.22),
            ("height", 0.2, 0.6),
            ("rounding", 0.0, 0.1),
        ],
        defaults: params(0.16, 0.0, 0.45, 0.03, 0.0, 0.0),
        reach: reach_cylinder,
    },
    ShapeDef {
        name: "octahedron",
        ranges: &[("size", 0.15, 0.25), ("rounding", 0.0, 0.12)],
        defaults: params(0.24, 0.0, 0.0, 0.03, 0.0, 0.0),
        reach: reach_polyhedron,
    },
    ShapeDef {
        name: "icosahedron",
        ranges: &[("size", 0.15, 0.3), ("rounding", 0.0, 0.12)],
        defaults: params(0.24, 0.0, 0.0, 0.03, 0.0, 0.0),
        reach: reach_icosahedron,
    },
    ShapeDef {
        name: "dodecahedron",
        ranges: &[("size", 0.15, 0.3), ("rounding", 0.0, 0.12)],
        defaults: params(0.24, 0.0, 0.0, 0.03, 0.0, 0.0),
        reach: reach_icosahedron,
    },
    ShapeDef {
        name: "trefoil",
        ranges: &[("size", 0.25, 0.4), ("thickness", 0.03, 0.08)],
        defaults: params(0.32, 0.06, 0.0, 0.0, 0.0, 0.0),
        reach: reach_knot,
    },
    ShapeDef {
        name: "mobius",
        ranges: &[
            ("size", 0.18, 0.3),
            ("thickness", 0.01, 0.05),
            ("width", 0.04, 0.14),
        ],
        defaults: params(0.26, 0.015, 0.0, 0.0, 0.13, 0.0),
        reach: reach_mobius,
    },
    ShapeDef {
        name: "suzanne",
        ranges: &[("size", 0.3, 0.36), ("rounding", 0.2, 0.4)],
        defaults: params(0.36, 0.0, 0.0, 0.3, 0.0, 0.0),
        reach: reach_suzanne,
    },
    ShapeDef {
        name: "sphube",
        ranges: &[("size", 0.15, 0.3), ("rounding", 0.0, 0.12)],
        defaults: params(0.24, 0.0, 0.0, 0.05, 0.0, 0.0),
        reach: reach_sphube,
    },
    ShapeDef {
        name: "goursat",
        ranges: &[("size", 0.18, 0.26)],
        defaults: params(0.22, 0.0, 0.0, 0.0, 0.0, 0.0),
        reach: reach_goursat,
    },
    ShapeDef {
        name: "gyroid",
        ranges: &[("size", 0.25, 0.4), ("thickness", 0.03, 0.07)],
        defaults: params(0.33, 0.05, 0.0, 0.0, 0.0, 0.0),
        reach: reach_gyroid,
    },
    ShapeDef {
        name: "tetrahedron",
        ranges: &[("size", 0.15, 0.3), ("rounding", 0.0, 0.12)],
        defaults: params(0.26, 0.0, 0.0, 0.03, 0.0, 0.0),
        reach: reach_tetrahedron,
    },
    ShapeDef {
        name: "cinquefoil",
        ranges: &[("size", 0.25, 0.38), ("thickness", 0.02, 0.05)],
        defaults: params(0.32, 0.045, 0.0, 0.0, 0.0, 0.0),
        reach: reach_knot,
    },
    ShapeDef {
        name: "torus knot",
        ranges: &[("size", 0.25, 0.38), ("thickness", 0.02, 0.05)],
        defaults: params(0.32, 0.045, 0.0, 0.0, 0.0, 0.0),
        reach: reach_knot,
    },
    ShapeDef {
        name: "arc",
        ranges: &[
            ("size", 0.18, 0.3),
            ("thickness", 0.04, 0.1),
            ("angle", 120.0, 320.0),
        ],
        defaults: params(0.24, 0.07, 0.0, 0.0, 0.0, 250.0),
        reach: reach_arc,
    },
    ShapeDef {
        name: "spike ball",
        ranges: &[("size", 0.42, 0.45), ("thickness", 0.13, 0.15)],
        defaults: params(0.45, 0.15, 0.0, 0.0, 0.0, 0.0),
        reach: reach_spike_ball,
    },
    ShapeDef {
        name: "pretzel",
        ranges: &[("size", 0.25, 0.4)],
        defaults: params(0.33, 0.0, 0.0, 0.0, 0.0, 0.0),
        reach: reach_pretzel,
    },
    ShapeDef {
        name: "star",
        ranges: &[("size", 0.25, 0.4)],
        defaults: params(0.33, 0.0, 0.0, 0.0, 0.0, 0.0),
        reach: reach_star,
    },
    ShapeDef {
        name: "stella",
        ranges: &[("size", 0.3, 0.42), ("rounding", 0.0, 0.02)],
        defaults: params(0.38, 0.0, 0.0, 0.01, 0.0, 0.0),
        reach: reach_stella,
    },
];

/// Every shape name, in index order.
pub fn shape_names() -> impl Iterator<Item = &'static str> {
    SHAPES.iter().map(|shape| shape.name)
}

fn find(name: &str) -> Option<&'static ShapeDef> {
    SHAPES.iter().find(|shape| shape.name == name)
}

/// What the shader's `uShape` means: 0 is no shape.
pub fn shape_index(name: &str) -> u32 {
    SHAPES
        .iter()
        .position(|shape| shape.name == name)
        .map_or(0, |index| index as u32 + 1)
}

/// Whether `control` is a slider `name` uses.
pub fn shape_uses(name: &str, control: &str) -> bool {
    find(name)
        .map(|shape| shape.ranges.iter().any(|(key, _, _)| *key == control))
        .unwrap_or(false)
}

/// The `(min, max)` range of a control, if the shape uses it.
pub fn shape_range(name: &str, control: &str) -> Option<(f32, f32)> {
    find(name).and_then(|shape| {
        shape
            .ranges
            .iter()
            .find(|(key, _, _)| *key == control)
            .map(|(_, min, max)| (*min, *max))
    })
}

/// The shape's slider ranges.
pub fn shape_ranges(name: &str) -> &'static [(&'static str, f32, f32)] {
    find(name).map(|shape| shape.ranges).unwrap_or(&[])
}

/// The shape's default control values.
pub fn shape_defaults(name: &str) -> ShapeParams {
    find(name).map(|shape| shape.defaults).unwrap_or_default()
}

/// Short of the volume's half width, less the sealed shell.
pub const LIMIT: f32 = 0.48;

/// Scale a shape down until it fits the volume; see `sdf.js: fitShape`.
///
/// Past the walls a shape is cut flat, and a part thinner than a cell
/// vanishes, so `min_thickness` is a floor applied before and after the fit.
pub fn fit_shape(name: &str, params: ShapeParams, offset: f32, min_thickness: f32) -> ShapeParams {
    let mut p = params;
    p.thickness = p.thickness.max(min_thickness);

    let Some(shape) = find(name) else {
        return p;
    };

    let scaled = |f: f32| {
        let mut q = p;
        q.offset = offset;
        q.size *= f;
        q.thickness *= f;
        q.height *= f;
        q.rounding *= f;
        q.width *= f;
        q
    };
    if (shape.reach)(&scaled(1.0)) <= LIMIT {
        return p;
    }

    let (mut lo, mut hi) = (0.0_f32, 1.0_f32);
    for _ in 0..24 {
        let mid = 0.5 * (lo + hi);
        if (shape.reach)(&scaled(mid)) <= LIMIT {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    let mut fitted = scaled(lo);
    fitted.offset = 0.0;
    fitted.thickness = fitted.thickness.max(min_thickness);
    fitted
}

/// The largest `size` that still fits for `name` (`sdf.js: shapeMaxSize`).
pub fn shape_max_size(name: &str, params: ShapeParams, offset: f32) -> f32 {
    let Some(shape) = find(name) else {
        return 0.45;
    };
    let (mut lo, mut hi) = (0.0_f32, 1.0_f32);
    for _ in 0..24 {
        let mid = 0.5 * (lo + hi);
        let probe = ShapeParams {
            size: mid,
            offset,
            ..params
        };
        if (shape.reach)(&probe) <= LIMIT {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    lo
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shape_zero_is_none_and_sphere_is_one() {
        assert_eq!(shape_index("none"), 0);
        assert_eq!(shape_index(""), 0);
        assert_eq!(shape_index("sphere"), 1);
        assert_eq!(shape_index("stella"), SHAPES.len() as u32);
    }

    #[test]
    fn every_shape_has_a_name_and_ranges() {
        assert_eq!(SHAPES.len(), 21);
        for shape in SHAPES {
            assert!(!shape.name.is_empty());
            assert!(!shape.ranges.is_empty(), "{} has no sliders", shape.name);
            assert!(shape_index(shape.name) > 0);
        }
    }

    #[test]
    fn ranges_match_the_reference_for_a_few_shapes() {
        assert_eq!(shape_range("sphere", "size"), Some((0.15, 0.3)));
        assert_eq!(shape_range("torus", "thickness"), Some((0.03, 0.1)));
        assert_eq!(shape_range("arc", "angle"), Some((120.0, 320.0)));
        assert!(shape_uses("mobius", "width"));
        assert!(!shape_uses("sphere", "width"));
    }

    #[test]
    fn reach_matches_the_reference_formulas() {
        let boxed = shape_defaults("box");
        assert!((reach_box(&boxed) - rounded(boxed.size, SQRT3, boxed.rounding)).abs() < 1e-6);
        let tetra = shape_defaults("tetrahedron");
        assert!(
            (reach_tetrahedron(&tetra) - rounded(tetra.size / SQRT3, 3.0, tetra.rounding)).abs()
                < 1e-6
        );
    }

    #[test]
    fn fit_shape_scales_a_huge_shape_inside_the_volume() {
        let mut params = shape_defaults("spike ball");
        params.size = 4.0;
        params.thickness = 2.0;
        let offset = 0.05;
        let fitted = fit_shape("spike ball", params, offset, 0.01);
        let shape = find("spike ball").expect("shape");
        let probe = ShapeParams { offset, ..fitted };
        assert!((shape.reach)(&probe) <= LIMIT + 1e-4);
        assert!(fitted.size < params.size);
    }

    #[test]
    fn fit_shape_leaves_a_small_shape_alone_but_floors_thickness() {
        let params = shape_defaults("sphere");
        let fitted = fit_shape("sphere", params, 0.05, 0.02);
        assert_eq!(fitted.size, params.size);
        assert_eq!(fitted.thickness, 0.02);
        // No shape: only the thickness floor applies.
        let none = fit_shape("none", params, 0.05, 0.02);
        assert_eq!(none.size, params.size);
        assert_eq!(none.thickness, 0.02);
    }
}
