//! `2/subjects.js` — what bursts, and how. Colours are the sRGB hex values the
//! source passes to three's `Color.set`, converted to linear here exactly as
//! three does (`ColorManagement`: hex -> linear-sRGB working space).
//!
//! `shell.pattern`: 0 plain, 1 citrus glands, 2 speckle, 3 ripple, 4 plaster/
//! rock, 5 bronze, 6 obsidian, 7 thin film. `burst`: radial or side.
//! `disabled` subjects (lava) are kept in the table but, as upstream, are not
//! offered in the panel — the `subject` prop index stops before them… they are
//! placed after `chocolate` upstream, so the prop range covers indices
//! 0..=8 skipping lava (see `subject_by_index`).

#![forbid(unsafe_code)]

/// One subject's shell/fill/core/spray/fracture description.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Subject {
    pub thickness: f32,
    pub pieces: usize,
    /// `"radial"` or `"side"`.
    pub burst_radial: bool,
    /// `"white" | "grey" | "slate" | "dark" | "night"`.
    pub set: &'static str,
    pub shell: Shell,
    pub core: Option<Core>,
    pub fill: Option<Fill>,
    pub spray: Spray,
    pub fracture_warp: Option<f32>,
    pub fracture_stretch: Option<f32>,
    pub disabled: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shell {
    pub outer: [f32; 3],
    pub inner: [f32; 3],
    pub outer_rough: f32,
    pub inner_rough: f32,
    pub rim: f32,
    pub pattern: f32,
    pub specular: f32,
    pub through: f32,
    pub metal: f32,
    pub glow_color: [f32; 3],
    pub glow: f32,
    pub rim_color: [f32; 3],
    pub rim_light: f32,
    /// `{ index, base, thin, thick }` (nm) for pattern 7.
    pub film: Option<[f32; 4]>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Core {
    pub color: [f32; 3],
    pub rough: f32,
    pub specular: f32,
    pub glow_color: [f32; 3],
    pub glow: f32,
    pub molten: f32,
    pub burn: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fill {
    pub color: [f32; 3],
    pub rough: f32,
    pub through: f32,
    pub sacs: f32,
    pub chunks: usize,
    pub lumpy: f32,
    pub glow_color: [f32; 3],
    pub glow: f32,
    pub molten: f32,
    pub burn: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spray {
    pub drops: f32,
    pub drop_color: Option<[f32; 3]>,
    pub drop_glow_color: [f32; 3],
    pub drop_glow: f32,
    pub chips: f32,
    pub flecks: f32,
    pub chip_stretch: f32,
    pub chip_thin: f32,
    pub chip_size: f32,
    pub big_chips: f32,
}

/// three.js `Color.set(hex)` in the default `ColorManagement` state: sRGB
/// hex -> linear working space. (`powf(x, 2.4)` is `x^12` rooted five ways;
/// the fifth root runs as fixed Newton iterations so this stays `const`.)
pub const fn srgb(hex: u32) -> [f32; 3] {
    const fn channel(v: u32) -> f32 {
        let c = v as f32 / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            let x = (c + 0.055) / 1.055;
            let x2 = x * x;
            let x4 = x2 * x2;
            let p = x4 * x4 * x4; // x^12
            let mut y = if p > 1.0 { p / 5.0 } else { 1.0 };
            let mut i = 0;
            while i < 80 {
                let y2 = y * y;
                y = (4.0 * y + p / (y2 * y2)) / 5.0;
                i += 1;
            }
            y
        }
    }
    [
        channel((hex >> 16) & 0xff),
        channel((hex >> 8) & 0xff),
        channel(hex & 0xff),
    ]
}

#[allow(clippy::too_many_arguments)]
const fn shell(
    outer: u32,
    inner: u32,
    outer_rough: f32,
    inner_rough: f32,
    rim: f32,
    pattern: f32,
    specular: f32,
    through: f32,
) -> Shell {
    Shell {
        outer: srgb(outer),
        inner: srgb(inner),
        outer_rough,
        inner_rough,
        rim,
        pattern,
        specular,
        through,
        metal: 0.0,
        glow_color: [0.0; 3],
        glow: 0.0,
        rim_color: [0.0; 3],
        rim_light: 0.0,
        film: None,
    }
}

const fn spray(drops: f32, chips: f32, flecks: f32) -> Spray {
    Spray {
        drops,
        drop_color: None,
        drop_glow_color: [0.0; 3],
        drop_glow: 0.0,
        chips,
        flecks,
        chip_stretch: 1.0,
        chip_thin: 1.0,
        chip_size: 1.0,
        big_chips: 1.0,
    }
}

/// `SUBJECTS` in source order (lava kept, `disabled`).
pub const SUBJECTS: &[(&str, Subject)] = &[
    (
        "shell",
        Subject {
            thickness: 0.07,
            pieces: 70,
            burst_radial: false,
            set: "grey",
            shell: shell(0xe9e8e4, 0x1b1b1e, 0.55, 0.45, 0.35, 0.0, 1.0, 0.0),
            core: Some(Core {
                color: srgb(0x141416),
                rough: 0.35,
                specular: 1.2,
                glow_color: [0.0; 3],
                glow: 0.0,
                molten: 0.0,
                burn: 0.0,
            }),
            fill: None,
            spray: spray(0.0, 1.0, 0.0),
            fracture_warp: None,
            fracture_stretch: None,
            disabled: false,
        },
    ),
    (
        "grapefruit",
        Subject {
            thickness: 0.09,
            pieces: 24,
            burst_radial: true,
            set: "white",
            shell: shell(0xf59410, 0xf6eadc, 0.3, 0.85, 0.2, 1.0, 1.0, 0.35),
            core: None,
            fill: Some(Fill {
                color: srgb(0xe03822),
                rough: 0.08,
                through: 1.2,
                sacs: 1.0,
                chunks: 30,
                lumpy: 1.0,
                glow_color: [0.0; 3],
                glow: 0.0,
                molten: 0.0,
                burn: 0.0,
            }),
            spray: Spray {
                drop_color: Some(srgb(0xf0522a)),
                ..spray(1.0, 0.0, 1.0)
            },
            fracture_warp: None,
            fracture_stretch: None,
            disabled: false,
        },
    ),
    (
        "porcelain",
        Subject {
            thickness: 0.05,
            pieces: 36,
            burst_radial: false,
            set: "white",
            shell: shell(0x1d3f8f, 0xeee8de, 0.06, 0.8, 0.12, 0.0, 1.6, 0.0),
            core: None,
            fill: None,
            spray: spray(0.0, 1.0, 0.0),
            fracture_warp: None,
            fracture_stretch: None,
            disabled: false,
        },
    ),
    (
        "egg",
        Subject {
            thickness: 0.025,
            pieces: 44,
            burst_radial: true,
            set: "white",
            shell: shell(0xd29a6a, 0xf3efe6, 0.65, 0.7, 0.5, 2.0, 0.8, 0.4),
            core: None,
            fill: Some(Fill {
                color: srgb(0xf3a20c),
                rough: 0.06,
                through: 1.0,
                sacs: 0.0,
                chunks: 14,
                lumpy: 0.4,
                glow_color: [0.0; 3],
                glow: 0.0,
                molten: 0.0,
                burn: 0.0,
            }),
            spray: Spray {
                drop_color: Some(srgb(0xf6b21e)),
                ..spray(1.0, 1.0, 0.0)
            },
            fracture_warp: None,
            fracture_stretch: None,
            disabled: false,
        },
    ),
    (
        "chocolate",
        Subject {
            thickness: 0.12,
            pieces: 20,
            burst_radial: true,
            set: "white",
            shell: shell(0x3b1d0e, 0x5a2f16, 0.12, 0.7, 0.3, 3.0, 1.3, 0.0),
            core: None,
            fill: Some(Fill {
                color: srgb(0xc86a14),
                rough: 0.05,
                through: 0.8,
                sacs: 0.0,
                chunks: 18,
                lumpy: 0.6,
                glow_color: [0.0; 3],
                glow: 0.0,
                molten: 0.0,
                burn: 0.0,
            }),
            spray: Spray {
                drop_color: Some(srgb(0xc86a14)),
                ..spray(1.0, 1.0, 0.0)
            },
            fracture_warp: None,
            fracture_stretch: None,
            disabled: false,
        },
    ),
    (
        "lava",
        Subject {
            thickness: 0.16,
            pieces: 34,
            burst_radial: true,
            set: "slate",
            shell: {
                let mut s = shell(0xe2e1dd, 0x2e2c2c, 0.95, 0.8, 0.28, 4.0, 0.5, 0.0);
                s.glow_color = srgb(0xff2804);
                s.glow = 6.0;
                s
            },
            core: Some(Core {
                color: srgb(0x2a1408),
                rough: 0.6,
                specular: 1.0,
                glow_color: srgb(0xff3a08),
                glow: 6.0,
                molten: 1.0,
                burn: 0.0,
            }),
            fill: Some(Fill {
                color: srgb(0x3a1a0a),
                rough: 0.5,
                through: 0.0,
                sacs: 0.0,
                chunks: 16,
                lumpy: 0.7,
                glow_color: srgb(0xff4a0c),
                glow: 5.0,
                molten: 0.85,
                burn: 0.0,
            }),
            spray: Spray {
                drop_color: Some(srgb(0x200800)),
                drop_glow_color: srgb(0xff6a1c),
                drop_glow: 24.0,
                ..spray(0.6, 1.0, 0.0)
            },
            fracture_warp: None,
            fracture_stretch: None,
            disabled: true,
        },
    ),
    (
        "obsidian",
        Subject {
            thickness: 0.045,
            pieces: 80,
            burst_radial: false,
            set: "night",
            shell: {
                let mut s = shell(0x050506, 0x3a0800, 0.04, 1.0, 0.35, 6.0, 0.7, 0.0);
                s.glow_color = srgb(0xff5a0e);
                s.glow = 4.0;
                s.rim_color = srgb(0x2fc8ff);
                s.rim_light = 0.35;
                s
            },
            core: None,
            fill: None,
            spray: Spray {
                chip_stretch: 2.6,
                chip_thin: 0.3,
                chip_size: 0.6,
                big_chips: 0.0,
                ..spray(0.0, 0.8, 0.0)
            },
            fracture_warp: Some(0.05),
            fracture_stretch: Some(0.3),
            disabled: false,
        },
    ),
    (
        "bronze",
        Subject {
            thickness: 0.07,
            pieces: 48,
            burst_radial: false,
            set: "dark",
            shell: {
                let mut s = shell(0x7a5a34, 0x3f6e5c, 0.32, 0.8, 0.3, 5.0, 1.0, 0.0);
                s.metal = 1.0;
                s
            },
            core: None,
            fill: None,
            spray: spray(0.0, 1.0, 0.0),
            fracture_warp: None,
            fracture_stretch: None,
            disabled: false,
        },
    ),
    (
        "iridescent",
        Subject {
            thickness: 0.05,
            pieces: 60,
            burst_radial: false,
            set: "dark",
            shell: {
                let mut s = shell(0x000000, 0x1a1a1e, 0.06, 0.35, 0.3, 7.0, 1.0, 0.0);
                s.film = Some([1.38, 2.6, 260.0, 620.0]);
                s
            },
            core: None,
            fill: None,
            spray: Spray {
                chip_thin: 0.6,
                chip_size: 0.8,
                ..spray(0.0, 1.0, 0.0)
            },
            fracture_warp: None,
            fracture_stretch: None,
            disabled: false,
        },
    ),
];

/// The presented subjects (panel order): every non-disabled entry, in source
/// order — shell, grapefruit, porcelain, egg, chocolate, obsidian, bronze,
/// iridescent. This is the `subject` prop's index space (0..=7).
pub fn subject_by_index(index: usize) -> &'static Subject {
    let mut seen = 0usize;
    for (name, subject) in SUBJECTS {
        if subject.disabled {
            continue;
        }
        if seen == index {
            let _ = name;
            return subject;
        }
        seen += 1;
    }
    &SUBJECTS[0].1
}

/// Shape names in `SHAPES` order; the `shape` prop's index space (0..=5).
pub const SHAPES: &[&str] = &[
    "sphere",
    "torus",
    "rounded cube",
    "icosahedron",
    "dodecahedron",
    "suzanne",
];

/// `SETS[subject.set]`: `(background linear rgb, vignette, exposure, bloom)`.
/// The source stores background as three.js `Color.setRGB` values in the
/// working (linear) space already (`pipeline.background.setRGB(...)`).
pub fn set_values(set: &str) -> ([f32; 3], f32, f32, f32) {
    match set {
        "white" => ([16.0, 16.0, 16.0], 0.06, 0.62, 0.03),
        "grey" => ([0.55, 0.56, 0.58], 0.5, 0.9, 0.03),
        "slate" => ([0.2, 0.21, 0.23], 0.6, 0.9, 0.07),
        "dark" => ([0.035, 0.035, 0.038], 0.55, 1.1, 0.03),
        // "night"
        _ => ([0.012, 0.014, 0.02], 0.6, 1.1, 0.16),
    }
}
