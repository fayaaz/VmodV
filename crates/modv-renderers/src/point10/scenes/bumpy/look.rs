//! The material "look": every uniform the reference's panel and URL state can
//! touch, the fifty bundled presets, and their URL-string application.
//!
//! Port of `modules/presets.js` and the schema half of `modules/urlState.js`
//! (MIT, Jaume Sanchez / thespite). A preset is a URL-encoded field list; the
//! fields are applied in schema order because `mat` resets everything after it
//! and `trans` decides which material counts as the outer one. Geometry fields
//! are skipped when a preset is selected (they belong to the Scene controls),
//! exactly like the reference's `GEOMETRY_FIELDS`.

#![forbid(unsafe_code)]

/// The six environment probes, in the reference's order.
pub const ENVIRONMENTS: &[&str] = &["studio", "sunrise", "street", "sunset", "overcast", "room"];

/// The ten normal maps: `(name, file under resources/point10/textures)`.
pub const NORMAL_MAPS: &[(&str, &str)] = &[
    ("organic", "bumpy/723-normal.jpg"),
    ("cells", "bumpy/cells-normal.jpg"),
    ("crinkle", "bumpy/ice-snow.jpg"),
    ("crumple", "bumpy/crumple-normal.jpg"),
    ("cracked", "bumpy/cracked-normal.jpg"),
    ("rock", "bumpy/rock-normal.jpg"),
    ("ridges", "bumpy/ridges-normal.jpg"),
    ("weave", "bumpy/carbon-fiber.jpg"),
    ("tread", "bumpy/tread-normal.jpg"),
    ("quilted", "bumpy/quilted-normal.jpg"),
];

/// The three blob motions (`motionNames` in `blobMotion.js`).
pub const MOTION_NAMES: &[&str] = &["legacy", "drift", "orbit"];

/// `Look::motion` as the index the field shader uses (unknown → drift).
pub fn motion_index(name: &str) -> usize {
    MOTION_NAMES
        .iter()
        .position(|candidate| *candidate == name)
        .unwrap_or(1)
}

/// One surface material's uniforms (`createSurfaceMaterial`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Surface {
    /// Index into [`NORMAL_MAPS`].
    pub normal_map: usize,
    /// Normal-map strength.
    pub normal_scale: f32,
    /// Triplanar texture scale.
    pub tex_scale: f32,
    /// Base colour (0..1 components, as the reference stores them).
    pub color: [f32; 3],
    /// Colour strength.
    pub tint: f32,
    /// Specular strength.
    pub specular: f32,
    /// Subsurface-ish glow.
    pub use_sss: f32,
    /// Screen blend.
    pub use_screen: f32,
    /// Roughness.
    pub roughness: f32,
    /// Metalness.
    pub metalness: f32,
    /// Glass amount (outer only).
    pub transmission: f32,
    /// Glass path length.
    pub thickness: f32,
    /// Refraction bend.
    pub refraction: f32,
    /// Per-channel dispersion.
    pub dispersion: f32,
    /// Backdrop blur.
    pub blur_strength: f32,
    /// Scatter lobe jitter.
    pub scatter: f32,
    /// Absorption tint.
    pub absorption: [f32; 3],
    /// Absorption density.
    pub density: f32,
    /// Fresnel weight.
    pub fresnel: f32,
    /// Gloss (specular F0).
    pub gloss: f32,
    /// How much the background reflection replaces the environment.
    pub backdrop_mix: f32,
}

impl Default for Surface {
    fn default() -> Self {
        Self {
            normal_map: 0,
            normal_scale: 1.0,
            tex_scale: 5.0,
            color: [0.0; 3],
            tint: 0.0,
            specular: 1.0,
            use_sss: 1.0,
            use_screen: 0.0,
            roughness: 0.25,
            metalness: 0.0,
            transmission: 0.0,
            thickness: 1.0,
            refraction: 0.35,
            dispersion: 0.2,
            blur_strength: 2.5,
            scatter: 1.0,
            absorption: [1.0; 3],
            density: 1.8,
            fresnel: 1.0,
            gloss: 0.0,
            backdrop_mix: 0.65,
        }
    }
}

/// Ambient-occlusion and shadow settings.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ao {
    /// Resolve strength (an exponent).
    pub strength: f32,
    /// Screen-space radius.
    pub radius: f32,
    /// Normal bias.
    pub bias: f32,
    /// Distance attenuation `(constant, linear)`.
    pub attenuation: [f32; 2],
    /// Shadow ray length.
    pub shadow_distance: f32,
    /// Shadow ray start offset.
    pub shadow_bias: f32,
    /// Larger is a harder shadow.
    pub shadow_softness: f32,
    /// Tint applied where occlusion lands.
    pub color: [f32; 3],
}

impl Default for Ao {
    fn default() -> Self {
        Self {
            strength: 3.0,
            radius: 40.0,
            bias: 0.05,
            attenuation: [1.0, 4.0],
            shadow_distance: 2.0,
            shadow_bias: 0.02,
            shadow_softness: 4.0,
            color: [
                0x2a as f32 / 255.0,
                0x2f as f32 / 255.0,
                0x3a as f32 / 255.0,
            ],
        }
    }
}

/// The grade pass (`finalShader`) plus bloom and FXAA.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Post {
    /// Bloom mix.
    pub bloom: f32,
    /// Bloom mip weighting.
    pub bloom_radius: f32,
    /// Bloom prefilter threshold.
    pub bloom_threshold: f32,
    /// Chromatic aberration, in pixels.
    pub aberration: f32,
    /// Vignette.
    pub vignette: f32,
    /// Film grain.
    pub grain: f32,
    /// Dither, in 8-bit steps.
    pub dither: f32,
    /// ACES tone mapping on.
    pub tone_mapping: bool,
    /// Exposure.
    pub exposure: f32,
    /// FXAA on.
    pub fxaa: bool,
}

impl Default for Post {
    fn default() -> Self {
        Self {
            bloom: 0.35,
            bloom_radius: 0.5,
            bloom_threshold: 0.35,
            aberration: 6.0,
            vignette: 0.35,
            grain: 0.05,
            dither: 1.0,
            tone_mapping: true,
            exposure: 1.0,
            fxaa: true,
        }
    }
}

/// The background gradient sphere.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Background {
    /// Sky colour.
    pub sky: [f32; 3],
    /// Ground colour.
    pub ground: [f32; 3],
}

impl Default for Background {
    fn default() -> Self {
        Self {
            sky: [0.0; 3],
            ground: [0.0; 3],
        }
    }
}

/// The whole tweakable state, mirroring the reference's `app.state` and the
/// uniforms its URL schema serialises.
#[derive(Clone, Debug, PartialEq)]
pub struct Look {
    /// Resolution of the metaball field grid (20..80 in practice).
    pub resolution: f32,
    /// Resolution of the inner core's meshing.
    pub core_resolution: f32,
    /// Whether the blobs contribute to the field.
    pub blobs_on: bool,
    /// Blob count.
    pub num_blobs: f32,
    /// Isosurface level of the outer shell.
    pub isolation: f32,
    /// Animation speed.
    pub speed: f32,
    /// Index into [`MOTION_NAMES`].
    pub motion: usize,
    /// Field smoothing (0 = off).
    pub smoothing: f32,
    /// Shape index: 0 = none, otherwise `shape_index(name)`.
    pub shape: u32,
    /// Shape sliders.
    pub shape_size: f32,
    pub shape_thickness: f32,
    pub shape_rounding: f32,
    pub shape_height: f32,
    pub shape_width: f32,
    pub shape_angle: f32,
    /// Twist per axis, in degrees.
    pub axis_twist: [f32; 3],
    /// Pointer twist strength.
    pub twist_strength: f32,
    /// Pointer twist radius.
    pub twist_radius: f32,
    /// The outer shell's material.
    pub outer: Surface,
    /// The inner core's material.
    pub core: Surface,
    /// Isosurface level of the core.
    pub core_isolation: f32,
    /// Draw the far glass wall.
    pub far_wall: bool,
    /// Occlude the core behind the near wall.
    pub core_occlusion: bool,
    /// AO settings.
    pub ao: Ao,
    /// Post settings.
    pub post: Post,
    /// Background gradient.
    pub background: Background,
    /// Index into [`ENVIRONMENTS`].
    pub environment: usize,
    /// Environment intensity.
    pub env_intensity: f32,
    /// Wireframe.
    pub wireframe: bool,
}

impl Default for Look {
    fn default() -> Self {
        Self {
            resolution: 50.0,
            core_resolution: 50.0,
            blobs_on: true,
            num_blobs: 20.0,
            isolation: 80.0,
            speed: 1.0,
            motion: 1,
            smoothing: 0.0,
            shape: 0,
            shape_size: 0.2,
            shape_thickness: 0.055,
            shape_rounding: 0.14,
            shape_height: 0.28,
            shape_width: 0.1,
            shape_angle: 252.0,
            axis_twist: [0.0; 3],
            twist_strength: 0.0,
            twist_radius: 0.28,
            outer: Surface::default(),
            core: Surface::default(),
            core_isolation: 170.0,
            far_wall: true,
            core_occlusion: true,
            ao: Ao::default(),
            post: Post::default(),
            background: Background::default(),
            environment: 0,
            env_intensity: 1.0,
            wireframe: false,
        }
    }
}

/// The fields a preset never applies when selected (`GEOMETRY_FIELDS`).
pub const GEOMETRY_FIELDS: &[&str] = &[
    "res", "cres", "blobson", "blobs", "iso", "speed", "motion", "smooth", "shape", "ssize",
    "sthick", "sround", "sheight", "swidth", "sangle", "twx", "twy", "twz",
];

/// The schema's field order (`buildSchema`): `mat` first, `trans` second.
pub const SCHEMA_ORDER: &[&str] = &[
    "mat", "trans", "res", "cres", "blobson", "blobs", "iso", "speed", "motion", "smooth", "shape",
    "ssize", "sthick", "sround", "sheight", "swidth", "sangle", "twx", "twy", "twz", "onrgh",
    "onmet", "env", "envi", "term", "wire", "dbg", "dbgs", "onmap", "onrm", "otex", "otint",
    "oalb", "ospec", "sss", "scrn", "sky", "gnd", "inrgh", "inmet", "inmap", "inrm", "intex",
    "inalb", "inspec", "insss", "inscrn", "intint", "corelv", "oabs", "thick", "refr", "disp",
    "iblur", "scat", "dens", "rim", "refl", "gloss", "indens", "farwall", "aostr", "aorad",
    "aobias", "aonear", "aofar", "aocol", "aocore", "bloom", "bloomr", "bloomt", "ab", "vig",
    "grain", "dith", "aces", "expo", "fxaa",
];

/// A preset's hard-coded material fields (the three block presets).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BlockPreset {
    /// Outer normal-map index.
    pub normal_map: Option<usize>,
    /// Outer normal scale.
    pub normal_scale: Option<f32>,
    /// Outer texture scale.
    pub tex_scale: Option<f32>,
    /// Outer SSS.
    pub use_sss: Option<f32>,
    /// Outer screen blend.
    pub use_screen: Option<f32>,
    /// Outer roughness.
    pub roughness: Option<f32>,
    /// Outer metalness.
    pub metalness: Option<f32>,
    /// Outer colour.
    pub color: Option<[f32; 3]>,
    /// Background ground.
    pub ground: Option<[f32; 3]>,
    /// Background sky.
    pub sky: Option<[f32; 3]>,
    /// Glass amount.
    pub transmission: Option<f32>,
    /// Glass absorption tint.
    pub transmission_tint: Option<[f32; 3]>,
    /// Core isolation.
    pub core_isolation: Option<f32>,
    /// Glass thickness.
    pub thickness: Option<f32>,
    /// Glass refraction.
    pub refraction: Option<f32>,
    /// Glass dispersion.
    pub dispersion: Option<f32>,
    /// Glass blur.
    pub blur_strength: Option<f32>,
    /// Glass density.
    pub density: Option<f32>,
    /// Glass fresnel.
    pub fresnel: Option<f32>,
    /// Glass backdrop mix.
    pub backdrop_mix: Option<f32>,
    /// Core colour.
    pub inside_color: Option<[f32; 3]>,
    /// Core roughness.
    pub inside_roughness: Option<f32>,
    /// Core normal scale.
    pub inside_normal_scale: Option<f32>,
    /// Core texture scale.
    pub inside_tex_scale: Option<f32>,
    /// Core SSS.
    pub inside_use_sss: Option<f32>,
}

impl BlockPreset {
    /// Every field unset (const so the preset table can spread it).
    pub const EMPTY: Self = Self {
        normal_map: None,
        normal_scale: None,
        tex_scale: None,
        use_sss: None,
        use_screen: None,
        roughness: None,
        metalness: None,
        color: None,
        ground: None,
        sky: None,
        transmission: None,
        transmission_tint: None,
        core_isolation: None,
        thickness: None,
        refraction: None,
        dispersion: None,
        blur_strength: None,
        density: None,
        fresnel: None,
        backdrop_mix: None,
        inside_color: None,
        inside_roughness: None,
        inside_normal_scale: None,
        inside_tex_scale: None,
        inside_use_sss: None,
    };
}

/// One entry of the reference's `presets` array.
pub struct Preset {
    /// Display name.
    pub name: &'static str,
    /// URL-encoded fields, for the link presets.
    pub url: Option<&'static str>,
    /// Hard-coded fields, for the block presets.
    pub block: Option<BlockPreset>,
}

/// The reference's fifty presets: three block looks, then the saved links, then
/// three legacy material presets.
pub static PRESETS: &[Preset] = &[
    Preset {
        name: "Blood Ice",
        url: Some(
            "mat=Flesh%20(Legacy)&trans=1&onrgh=0&onmet=0&env=studio&envi=1&onmap=crinkle&onrm=1&otex=5&otint=ffcccc&oalb=1&ospec=1&sss=0&scrn=0.24&sky=ff9184&gnd=b54134&inrgh=0.25&inmet=0&inmap=crinkle&inrm=1&intex=5&inalb=1&inspec=1&insss=1&inscrn=0&intint=ff5c49&corelv=170&oabs=ffffff&thick=1&refr=0.35&disp=0.2&iblur=12.4&scat=0.45&dens=1.8&rim=1.16&refl=1&gloss=0&indens=1.8&farwall=1&aostr=3&aorad=40&aobias=0.05&aonear=1&aofar=4&aocol=06070b&bloom=0.35&bloomr=0.5&bloomt=0.35&ab=6&vig=0.35&grain=0.05&dith=1&aces=1&expo=1&fxaa=1&wire=0&dbg=off&dbgs=1&aocore=1&term=off",
        ),
        block: None,
    },
    Preset {
        name: "Lagoon",
        url: Some(
            "mat=Flesh%20(Legacy)&trans=1&onrgh=0&onmet=0&env=sunrise&envi=0.48&term=off&wire=0&dbg=off&dbgs=1&onmap=weave&onrm=0&otex=6.9&otint=17ffc7&oalb=0.39&ospec=1&sss=0&scrn=0.1&sky=3386c2&gnd=002933&inrgh=0.13&inmet=0.12&inmap=weave&inrm=0&intex=9.7&inalb=1&inspec=1&insss=1&inscrn=1&intint=000000&corelv=80&oabs=5170e7&thick=0.15&refr=0.25&disp=1&iblur=32&scat=1.85&dens=2&rim=2.83&refl=1&gloss=0&indens=1.8&farwall=1&aostr=7.5&aorad=16&aobias=0.08&aonear=1.65&aofar=21.3&aocol=187b9f&aocore=1&bloom=2.39&bloomr=0.3&bloomt=1.55&ab=10.5&vig=0.1&grain=0.05&dith=0.3&aces=1&expo=2.03&fxaa=1",
        ),
        block: None,
    },
    Preset {
        name: "Life",
        url: Some(
            "mat=Flesh%20(Legacy)&trans=1&onrgh=0.01&onmet=0.14&env=overcast&envi=2.18&term=off&wire=0&dbg=off&dbgs=1&onmap=organic&onrm=0.19&otex=9.4&otint=ba3b9e&oalb=0.88&ospec=0.45&sss=0.09&scrn=0.48&sky=be96e4&gnd=b8545e&inrgh=1&inmet=0.95&inmap=crinkle&inrm=0&intex=1&inalb=1&inspec=1&insss=0.96&inscrn=0&intint=000000&corelv=169&oabs=54872c&thick=0.68&refr=0.38&disp=0.33&iblur=12&scat=0.35&dens=1&rim=2.33&refl=1&gloss=0.41&indens=1.8&farwall=1&aostr=9.9&aorad=109&aobias=0.105&aonear=0.1&aofar=18.1&aocol=bfaebd&aocore=0&bloom=2.55&bloomr=0.07&bloomt=0.74&ab=21&vig=0.45&grain=0.075&dith=2.4&aces=1&expo=2.37&fxaa=1",
        ),
        block: None,
    },
    Preset {
        name: "Iris",
        url: Some(
            "mat=Iris&trans=1&onrgh=0.28&onmet=0.46&env=sunrise&envi=0.48&term=off&wire=0&dbg=off&dbgs=1&onmap=crinkle&onrm=0.19&otex=1&otint=8a0063&oalb=1&ospec=1&sss=0.1&scrn=0&sky=febef5&gnd=600094&inrgh=0.39&inmet=0&inmap=organic&inrm=0&intex=23.8&inalb=0.96&inspec=1&insss=0.44&inscrn=0&intint=9900ff&corelv=80&oabs=000000&thick=0.41&refr=1.05&disp=1&iblur=26.4&scat=0.65&dens=0&rim=3&refl=1&gloss=0&indens=1.8&farwall=1&aostr=7.5&aorad=16&aobias=0.08&aonear=1.65&aofar=21.3&aocol=187b9f&aocore=1&bloom=2.39&bloomr=0.3&bloomt=1.55&ab=10.5&vig=0.1&grain=0.05&dith=0.3&aces=1&expo=2.03&fxaa=1",
        ),
        block: None,
    },
    Preset {
        name: "Water Droplets",
        url: Some(
            "mat=Carbon%20(Legacy)&trans=0.59&onrgh=0.25&onmet=0&env=studio&envi=1&term=off&wire=0&dbg=off&dbgs=1&onmap=crinkle&onrm=1.01&otex=1&otint=000000&oalb=1&ospec=1&sss=0&scrn=1&sky=7496ba&gnd=24466a&inrgh=0.25&inmet=0&inmap=weave&inrm=1&intex=10&inalb=1&inspec=1&insss=0&inscrn=1&intint=57a8ff&corelv=170&oabs=607790&thick=1&refr=0.35&disp=0.2&iblur=2.5&scat=0.35&dens=1.8&rim=0.94&refl=0.51&gloss=0&indens=1.8&farwall=1&aostr=3&aorad=40&aobias=0.05&aonear=1&aofar=4&aocol=06070b&aocore=1&bloom=0.35&bloomr=0.5&bloomt=0.35&ab=6&vig=0.35&grain=0.05&dith=1&aces=1&expo=1&fxaa=1",
        ),
        block: None,
    },
    Preset {
        name: "Lizard Couch",
        url: Some(
            "mat=Flesh%20(Legacy)&trans=1&onrgh=0&onmet=0&env=sunrise&envi=1&term=off&wire=0&dbg=off&dbgs=1&onmap=cells&onrm=0.11&otex=14.1&otint=000000&oalb=1&ospec=1&sss=1&scrn=0&sky=85fff1&gnd=10754e&inrgh=0.28&inmet=0.45&inmap=quilted&inrm=0.94&intex=5&inalb=1&inspec=1&insss=1&inscrn=0&intint=03b076&corelv=132&oabs=b8fffa&thick=0.71&refr=0.05&disp=0&iblur=3.2&scat=1&dens=3.7&rim=0&refl=1&gloss=0.09&indens=1.8&farwall=1&aostr=3&aorad=40&aobias=0.05&aonear=1&aofar=4&aocol=06070b&aocore=1&bloom=0.35&bloomr=0.5&bloomt=0.35&ab=6&vig=0.35&grain=0.05&dith=1&aces=1&expo=1&fxaa=1",
        ),
        block: None,
    },
    Preset {
        name: "Chlorophyll",
        url: Some(
            "mat=Carbon%20(Legacy)&trans=1&onrgh=0.16&onmet=0.53&env=sunrise&envi=1&term=off&wire=0&dbg=off&dbgs=1&onmap=weave&onrm=0.83&otex=24.9&otint=af7d60&oalb=0.14&ospec=1&sss=0&scrn=0&sky=f8fec8&gnd=5b6a24&inrgh=0.59&inmet=0.75&inmap=cells&inrm=1.42&intex=11.8&inalb=0.74&inspec=1&insss=1&inscrn=1&intint=eaff00&corelv=124&oabs=80901b&thick=0.11&refr=0.23&disp=0.41&iblur=31.2&scat=1.25&dens=1.7&rim=0&refl=0.73&gloss=0&indens=1.8&farwall=1&aostr=3&aorad=40&aobias=0.05&aonear=1&aofar=4&aocol=06070b&aocore=1&bloom=0.35&bloomr=0.5&bloomt=0.35&ab=6&vig=0.35&grain=0.05&dith=1&aces=1&expo=1&fxaa=1",
        ),
        block: None,
    },
    Preset {
        name: "Organic",
        url: Some(
            "mat=Amoeba%20(Legacy)&trans=1&onrgh=0.19&onmet=0&env=studio&envi=1&term=off&wire=0&dbg=off&dbgs=1&onmap=organic&onrm=0.08&otex=10&otint=ff6600&oalb=1&ospec=1&sss=0.35&scrn=0&sky=f3eebf&gnd=fe9162&inrgh=0.05&inmet=0&inmap=organic&inrm=0.45&intex=14&inalb=1&inspec=0.65&insss=0.38&inscrn=0&intint=00030f&corelv=130&oabs=ffffff&thick=1.5&refr=0.25&disp=0.26&iblur=5.2&scat=0.9&dens=1.8&rim=0.68&refl=0.69&gloss=0&indens=1.8&farwall=1&aostr=3&aorad=40&aobias=0.05&aonear=1&aofar=4&aocol=06070b&aocore=1&bloom=0.35&bloomr=0.5&bloomt=0.35&ab=6&vig=0.35&grain=0.05&dith=1&aces=1&expo=1&fxaa=1",
        ),
        block: None,
    },
    Preset {
        name: "Protected",
        url: Some(
            "mat=Flesh%20(Legacy)&trans=1&onrgh=0&onmet=0.29&env=studio&envi=1&term=off&wire=0&dbg=off&dbgs=1&onmap=tread&onrm=1.27&otex=7&otint=b000b3&oalb=0.86&ospec=0.24&sss=0.12&scrn=0.81&sky=8589ff&gnd=b63593&inrgh=0.26&inmet=0&inmap=cracked&inrm=0.26&intex=2.8&inalb=1&inspec=1&insss=1&inscrn=0&intint=7e47ff&corelv=216&oabs=db95cb&thick=0.34&refr=0.35&disp=0.19&iblur=11.6&scat=0&dens=1.4&rim=0.41&refl=0.52&gloss=0.32&indens=1.8&farwall=0&aostr=3&aorad=40&aobias=0.05&aonear=1&aofar=4&aocol=06070b&aocore=1&bloom=0.35&bloomr=0.5&bloomt=0.35&ab=6&vig=0.35&grain=0.05&dith=1&aces=1&expo=1&fxaa=1",
        ),
        block: None,
    },
    Preset {
        name: "Blue Glass",
        url: Some(
            "trans=1&onrgh=0&onmet=0&env=sunrise&envi=1.15&term=off&wire=0&dbg=off&dbgs=1&onmap=organic&onrm=0&otex=1&otint=ffffff&oalb=0.2&ospec=1&sss=0&scrn=0&sky=c2ddff&gnd=005ebd&inrgh=0.94&inmet=0&inmap=crinkle&inrm=0.3&intex=1&inalb=1&inspec=0.23&insss=1&inscrn=0&intint=1a4fcd&corelv=80&oabs=2465ff&thick=1.39&refr=0.3&disp=0.21&iblur=6&scat=0.2&dens=0.5&rim=1&refl=0.5&gloss=0&indens=5&farwall=1&aostr=2&aorad=40&aobias=0.05&aonear=1&aofar=4&aocol=06070b&aocore=0&bloom=0.3&bloomr=0.5&bloomt=0.35&ab=16&vig=0.4&grain=0.02&dith=1&aces=1&expo=1&fxaa=1",
        ),
        block: None,
    },
    Preset {
        name: "Breakfast",
        url: Some(
            "trans=1&onrgh=0&onmet=0&env=studio&envi=1.15&term=off&wire=0&dbg=off&dbgs=1&onmap=crinkle&onrm=0.56&otex=1&otint=ffffff&oalb=0.2&ospec=0&sss=0&scrn=0&sky=ffffff&gnd=b07003&inrgh=0&inmet=0&inmap=crinkle&inrm=0&intex=2.8&inalb=1&inspec=1&insss=1&inscrn=1&intint=8a5000&corelv=95&oabs=fefce1&thick=0.94&refr=0.08&disp=0.31&iblur=9.6&scat=1.2&dens=1.5&rim=0&refl=0&gloss=0&indens=5&farwall=0&aostr=2&aorad=40&aobias=0.05&aonear=1&aofar=4&aocol=06070b&aocore=0&bloom=0.3&bloomr=0.5&bloomt=0.35&ab=16&vig=0.4&grain=0.02&dith=1&aces=1&expo=1&fxaa=1",
        ),
        block: None,
    },
    Preset {
        name: "New Flesh",
        url: Some(
            "mat=Flesh%20(Legacy)&trans=0.4&onrgh=0.25&onmet=0&env=studio&envi=1&term=off&wire=0&dbg=off&dbgs=1&onmap=crinkle&onrm=1&otex=5&otint=b54134&oalb=1&ospec=1&sss=1&scrn=0&sky=ff9184&gnd=b54134&inrgh=0.25&inmet=0&inmap=crinkle&inrm=1&intex=5&inalb=1&inspec=1&insss=1&inscrn=0&intint=ff0000&corelv=170&oabs=b54134&thick=1.13&refr=0&disp=0.29&iblur=9.2&scat=1&dens=1.1&rim=1&refl=0.65&gloss=0&indens=1.8&farwall=1&aostr=3&aorad=40&aobias=0.05&aonear=1&aofar=4&aocol=06070b&aocore=1&bloom=0.35&bloomr=0.5&bloomt=0.35&ab=6&vig=0.35&grain=0.05&dith=1&aces=1&expo=1&fxaa=1",
        ),
        block: None,
    },
    Preset {
        name: "Opal",
        url: Some(
            "trans=1&onrgh=0.28&onmet=0&env=studio&envi=1.1&term=off&wire=0&dbg=off&dbgs=1&onmap=organic&onrm=0&otex=1&otint=ffd070&oalb=0&ospec=0.6&sss=0.8&scrn=0&sky=a4b4c4&gnd=6a7a8c&inrgh=0.9&inmet=0&inmap=organic&inrm=0&intex=1&inalb=1&inspec=0.3&insss=1&inscrn=0&intint=ff5070&corelv=105&oabs=6fe6ff&thick=1.2&refr=0.35&disp=0.9&iblur=7&scat=1&dens=1.1&rim=1.5&refl=0.3&gloss=0&indens=1&farwall=1&aostr=0.8&aorad=40&aobias=0.05&aonear=1&aofar=4&aocol=a8b4c6&aocore=0&bloom=0.5&bloomr=0.6&bloomt=0.3&ab=4&vig=0.15&grain=0.03&dith=1&aces=1&expo=1&fxaa=1",
        ),
        block: None,
    },
    Preset {
        name: "Frost",
        url: Some(
            "trans=1&onrgh=0.45&onmet=0&env=studio&envi=1&term=off&wire=0&dbg=off&dbgs=1&onmap=organic&onrm=0&otex=1&otint=eef0ff&oalb=0&ospec=1&sss=0.2&scrn=0&sky=e6d2c8&gnd=9c7a70&inrgh=0.9&inmet=0&inmap=organic&inrm=0&intex=1&inalb=1&inspec=0.2&insss=1&inscrn=0&intint=ff6a40&corelv=85&oabs=e6e8f5&thick=1&refr=0.25&disp=0.1&iblur=5&scat=1.2&dens=0.4&rim=0.8&refl=0.3&gloss=0&indens=1.8&farwall=1&aostr=1&aorad=40&aobias=0.05&aonear=1&aofar=4&aocol=b8bcc8&aocore=1&bloom=0.45&bloomr=0.5&bloomt=0.35&ab=4&vig=0.1&grain=0.03&dith=1&aces=1&expo=1.05&fxaa=1",
        ),
        block: None,
    },
    Preset {
        name: "Gills",
        url: Some(
            "trans=0.8&onrgh=0.03&onmet=0&env=studio&envi=0.8&term=off&wire=0&dbg=off&dbgs=1&onmap=ridges&onrm=0.52&otex=8&otint=3f6fd8&oalb=0.7&ospec=1&sss=1&scrn=0&sky=99c5ff&gnd=3c589a&inrgh=0.6&inmet=0&inmap=ridges&inrm=0.4&intex=8&inalb=1&inspec=0.3&insss=1&inscrn=0&intint=ff6a10&corelv=105&oabs=fff6ea&thick=1&refr=0.35&disp=0.2&iblur=2&scat=1&dens=0.3&rim=1&refl=0.1&gloss=0&indens=1.8&farwall=1&aostr=1.5&aorad=40&aobias=0.05&aonear=1&aofar=4&aocol=1a2a50&aocore=1&bloom=0.12&bloomr=0.5&bloomt=0.35&ab=4&vig=0.3&grain=0.03&dith=1&aces=1&expo=1&fxaa=1",
        ),
        block: None,
    },
    Preset {
        name: "Ember",
        url: Some(
            "trans=1&onrgh=0.35&onmet=0&env=studio&envi=1&term=off&wire=0&dbg=off&dbgs=1&onmap=crumple&onrm=0.2&otex=4&otint=ff5a2a&oalb=0&ospec=1&sss=0.3&scrn=0&sky=feec95&gnd=ff2e2e&inrgh=0.6&inmet=0&inmap=organic&inrm=0&intex=1&inalb=1&inspec=0.5&insss=1&inscrn=0&intint=ff8a20&corelv=115&oabs=e84a00&thick=1.2&refr=0.3&disp=0.1&iblur=6&scat=1.5&dens=4&rim=1&refl=0.3&gloss=0&indens=1.8&farwall=1&aostr=1.5&aorad=40&aobias=0.05&aonear=1&aofar=4&aocol=802010&aocore=1&bloom=0.35&bloomr=0.5&bloomt=0.35&ab=4&vig=0.2&grain=0.03&dith=1&aces=1&expo=1&fxaa=1",
        ),
        block: None,
    },
    Preset {
        name: "Amber",
        url: Some(
            "trans=1&onrgh=0.3&onmet=0&env=studio&envi=0.7&term=off&wire=0&dbg=off&dbgs=1&onmap=cracked&onrm=0.35&otex=6&otint=c07020&oalb=0&ospec=1&sss=0.4&scrn=0&sky=2a3a44&gnd=d8dcdf&inrgh=0.6&inmet=0&inmap=cracked&inrm=0.3&intex=1&inalb=1&inspec=0.5&insss=0.2&inscrn=0&intint=c86a20&corelv=220&oabs=e8903a&thick=1.3&refr=0.25&disp=0.05&iblur=3&scat=0.6&dens=3.2&rim=0.4&refl=0.1&gloss=0&indens=1.8&farwall=1&aostr=1.2&aorad=40&aobias=0.05&aonear=1&aofar=4&aocol=402010&aocore=1&bloom=0.3&bloomr=0.5&bloomt=0.35&ab=4&vig=0.3&grain=0.03&dith=1&aces=1&expo=1&fxaa=1",
        ),
        block: None,
    },
    Preset {
        name: "Flame",
        url: Some(
            "trans=1&onrgh=0.05&onmet=0&env=studio&envi=1&term=off&wire=0&dbg=off&dbgs=1&onmap=organic&onrm=0&otex=1&otint=ff7000&oalb=0&ospec=1&sss=0.9&scrn=0&sky=f6e2c8&gnd=d8a878&inrgh=0.3&inmet=0&inmap=organic&inrm=0&intex=1&inalb=1&inspec=0.5&insss=1&inscrn=0&intint=ff5c00&corelv=140&oabs=ff7000&thick=1.2&refr=0.35&disp=0.1&iblur=1.5&scat=0.5&dens=3.6&rim=1&refl=0.2&gloss=0&indens=1.8&farwall=1&aostr=1&aorad=40&aobias=0.05&aonear=1&aofar=4&aocol=8a6a50&aocore=1&bloom=0.35&bloomr=0.5&bloomt=0.35&ab=4&vig=0.15&grain=0.03&dith=1&aces=1&expo=1&fxaa=1",
        ),
        block: None,
    },
    Preset {
        name: "Candy",
        url: Some(
            "trans=1&onrgh=0.02&onmet=0&env=studio&envi=0.8&term=off&wire=0&dbg=off&dbgs=1&onmap=organic&onrm=0&otex=1&otint=ff4a00&oalb=1&ospec=1&sss=0.5&scrn=0&sky=e8e8e8&gnd=d4d4d4&inrgh=0.5&inmet=0&inmap=organic&inrm=0&intex=1&inalb=1&inspec=1&insss=0.5&inscrn=0&intint=ff4a00&corelv=130&oabs=ffffff&thick=0&refr=0&disp=0&iblur=0&scat=0&dens=0&rim=1.5&refl=0.4&gloss=0&indens=1.8&farwall=1&aostr=2&aorad=40&aobias=0.05&aonear=1&aofar=4&aocol=a02800&aocore=1&bloom=0.25&bloomr=0.5&bloomt=0.35&ab=4&vig=0.1&grain=0.03&dith=1&aces=1&expo=0.9&fxaa=1",
        ),
        block: None,
    },
    Preset {
        name: "Prism",
        url: Some(
            "trans=1&onrgh=0.02&onmet=0&env=studio&envi=1&term=off&wire=0&dbg=off&dbgs=1&onmap=organic&onrm=0&otex=1&otint=ff6ad0&oalb=0&ospec=1&sss=0.7&scrn=0&sky=b4b0c8&gnd=9888b8&inrgh=0.3&inmet=0&inmap=organic&inrm=0&intex=1&inalb=1&inspec=0.5&insss=0.8&inscrn=0&intint=c060ff&corelv=150&oabs=e890e8&thick=1&refr=0.5&disp=0.9&iblur=1&scat=0.3&dens=1.4&rim=1.5&refl=0.4&gloss=0&indens=1.8&farwall=1&aostr=0.8&aorad=40&aobias=0.05&aonear=1&aofar=4&aocol=a090c0&aocore=1&bloom=0.4&bloomr=0.5&bloomt=0.35&ab=4&vig=0.15&grain=0.03&dith=1&aces=1&expo=1&fxaa=1",
        ),
        block: None,
    },
    Preset {
        name: "Gummy",
        url: Some(
            "trans=0.9&onrgh=0.08&onmet=0&env=studio&envi=1&term=off&wire=0&dbg=off&dbgs=1&onmap=organic&onrm=0&otex=1&otint=ff5060&oalb=0&ospec=1&sss=1&scrn=0&sky=ffe4d6&gnd=e8a090&inrgh=0.7&inmet=0&inmap=organic&inrm=0&intex=1&inalb=1&inspec=0.5&insss=1&inscrn=0&intint=ff5040&corelv=95&oabs=ff4050&thick=1.2&refr=0.3&disp=0.1&iblur=5&scat=1.5&dens=4.5&rim=1.2&refl=0.3&gloss=0&indens=1.8&farwall=1&aostr=1&aorad=40&aobias=0.05&aonear=1&aofar=4&aocol=d09090&aocore=1&bloom=0.4&bloomr=0.5&bloomt=0.35&ab=4&vig=0.1&grain=0.03&dith=1&aces=1&expo=1&fxaa=1",
        ),
        block: None,
    },
    Preset {
        name: "Splash",
        url: Some(
            "trans=1&onrgh=0.01&onmet=0&env=studio&envi=1&term=off&wire=0&dbg=off&dbgs=1&onmap=organic&onrm=0&otex=1&otint=e0206a&oalb=0&ospec=1&sss=1&scrn=0&sky=c8b8e8&gnd=7a60b0&inrgh=0.2&inmet=0&inmap=organic&inrm=0&intex=1&inalb=1&inspec=0.5&insss=0.5&inscrn=0&intint=ff70b0&corelv=170&oabs=f070c0&thick=1.2&refr=0.6&disp=1&iblur=0.5&scat=0.2&dens=2.2&rim=1.8&refl=0.35&gloss=0&indens=1.8&farwall=1&aostr=0.6&aorad=40&aobias=0.05&aonear=1&aofar=4&aocol=b090b0&aocore=1&bloom=0.4&bloomr=0.5&bloomt=0.35&ab=4&vig=0.1&grain=0.03&dith=1&aces=1&expo=1&fxaa=1",
        ),
        block: None,
    },
    Preset {
        name: "Crystal",
        url: Some(
            "trans=1&onrgh=0.02&onmet=0&env=studio&envi=0.8&term=off&wire=0&dbg=off&dbgs=1&onmap=organic&onrm=0&otex=1&otint=ff6a20&oalb=0&ospec=1&sss=0.5&scrn=0&sky=5a5452&gnd=2a2624&inrgh=0.8&inmet=0&inmap=organic&inrm=0&intex=1&inalb=1&inspec=0&insss=1&inscrn=0&intint=ff3000&corelv=110&oabs=ffb080&thick=1&refr=0.4&disp=0.3&iblur=0.5&scat=0.2&dens=1&rim=0.7&refl=0.15&gloss=0&indens=0.3&farwall=1&aostr=0.5&aorad=40&aobias=0.05&aonear=1&aofar=4&aocol=909090&aocore=1&bloom=0.7&bloomr=0.5&bloomt=0.2&ab=4&vig=0.1&grain=0.03&dith=1&aces=1&expo=1&fxaa=1",
        ),
        block: None,
    },
    Preset {
        name: "Cobalt",
        url: Some(
            "trans=1&onrgh=0.02&onmet=0&env=studio&envi=1&term=off&wire=0&dbg=off&dbgs=1&onmap=organic&onrm=0&otex=1&otint=2060ff&oalb=0&ospec=1&sss=0.5&scrn=0&sky=eeeeee&gnd=a6a6f2&inrgh=0.3&inmet=0&inmap=organic&inrm=0&intex=1&inalb=1&inspec=0.5&insss=0.2&inscrn=0&intint=0a2090&corelv=200&oabs=0a40e8&thick=1.2&refr=0.5&disp=0.1&iblur=0.5&scat=0.2&dens=3&rim=1.3&refl=0.35&gloss=0&indens=1.8&farwall=1&aostr=1&aorad=40&aobias=0.05&aonear=1&aofar=4&aocol=2030a0&aocore=1&bloom=0.3&bloomr=0.5&bloomt=0.35&ab=4&vig=0.15&grain=0.03&dith=1&aces=1&expo=1&fxaa=1",
        ),
        block: None,
    },
    Preset {
        name: "Ink",
        url: Some(
            "trans=1&onrgh=0.3&onmet=0&env=studio&envi=1&term=off&wire=0&dbg=off&dbgs=1&onmap=organic&onrm=0&otex=1&otint=ff0090&oalb=0&ospec=1&sss=0.9&scrn=0&sky=ffffff&gnd=c388b3&inrgh=0.7&inmet=0&inmap=organic&inrm=0&intex=1&inalb=1&inspec=0.1&insss=0.2&inscrn=0&intint=500040&corelv=95&oabs=ff30b0&thick=1&refr=0.3&disp=0.1&iblur=6&scat=1.5&dens=2.2&rim=1&refl=0.15&gloss=0&indens=1.8&farwall=1&aostr=0.6&aorad=40&aobias=0.05&aonear=1&aofar=4&aocol=909090&aocore=1&bloom=0.4&bloomr=0.5&bloomt=0.35&ab=4&vig=0.1&grain=0.08&dith=1&aces=1&expo=1&fxaa=1",
        ),
        block: None,
    },
    Preset {
        name: "Aura",
        url: Some(
            "trans=1&onrgh=0.5&onmet=0&env=studio&envi=1&term=off&wire=0&dbg=off&dbgs=1&onmap=organic&onrm=0&otex=1&otint=ff4020&oalb=0&ospec=1&sss=1&scrn=0&sky=70c8f0&gnd=f5a860&inrgh=0.8&inmet=0&inmap=organic&inrm=0&intex=1&inalb=1&inspec=0.5&insss=0.5&inscrn=0&intint=100060&corelv=100&oabs=1040ff&thick=1.2&refr=0.3&disp=0.6&iblur=10&scat=2.5&dens=3.5&rim=1.5&refl=0.3&gloss=0&indens=1.8&farwall=1&aostr=0.5&aorad=40&aobias=0.05&aonear=1&aofar=4&aocol=5060a0&aocore=1&bloom=0.6&bloomr=0.8&bloomt=0.35&ab=4&vig=0.1&grain=0.03&dith=1&aces=1&expo=1&fxaa=1",
        ),
        block: None,
    },
    Preset {
        name: "Ribbon",
        url: Some(
            "trans=1&onrgh=0.05&onmet=0&env=studio&envi=1&term=off&wire=0&dbg=off&dbgs=1&onmap=organic&onrm=0&otex=1&otint=4a70ff&oalb=0&ospec=1&sss=0.6&scrn=0&sky=dce4ff&gnd=8a9ee0&inrgh=0.4&inmet=0&inmap=organic&inrm=0&intex=1&inalb=1&inspec=0.5&insss=0.6&inscrn=0&intint=2a50e0&corelv=150&oabs=6a90ff&thick=1.2&refr=0.4&disp=0.25&iblur=3&scat=0.8&dens=2&rim=1.4&refl=0.35&gloss=0&indens=1.8&farwall=1&aostr=0.4&aorad=40&aobias=0.05&aonear=1&aofar=4&aocol=8090c0&aocore=1&bloom=0.5&bloomr=0.5&bloomt=0.35&ab=4&vig=0.05&grain=0.03&dith=1&aces=1&expo=1.1&fxaa=1",
        ),
        block: None,
    },
    Preset {
        name: "Satin",
        url: Some(
            "trans=0&onrgh=0.25&onmet=0.6&env=studio&envi=1.1&term=off&wire=0&dbg=off&dbgs=1&onmap=ridges&onrm=0.2&otex=12&otint=e06a7a&oalb=1&ospec=1&sss=0.8&scrn=0&sky=e2c4ec&gnd=dcbce6&inrgh=0.5&inmet=0&inmap=organic&inrm=0&intex=1&inalb=1&inspec=0.5&insss=0.5&inscrn=0&intint=ffffff&corelv=130&oabs=ffffff&thick=1&refr=0.35&disp=0.2&iblur=5&scat=1&dens=1&rim=1.4&refl=0.3&gloss=0&indens=1.8&farwall=1&aostr=1.2&aorad=40&aobias=0.05&aonear=1&aofar=4&aocol=a04050&aocore=1&bloom=0.4&bloomr=0.5&bloomt=0.35&ab=4&vig=0.05&grain=0.03&dith=1&aces=1&expo=1&fxaa=1",
        ),
        block: None,
    },
    Preset {
        name: "Bubblegum",
        url: Some(
            "trans=0.9&onrgh=0.02&onmet=0&env=studio&envi=1&term=off&wire=0&dbg=off&dbgs=1&onmap=organic&onrm=0&otex=1&otint=ff50b0&oalb=0&ospec=1&sss=0.8&scrn=0&sky=ffe0ec&gnd=f0a8c8&inrgh=0.3&inmet=0&inmap=organic&inrm=0&intex=1&inalb=1&inspec=0.5&insss=0.8&inscrn=0&intint=ff40a0&corelv=120&oabs=ff60c0&thick=1.1&refr=0.35&disp=0.5&iblur=1.5&scat=0.5&dens=2.5&rim=1.6&refl=0.35&gloss=0&indens=1.8&farwall=1&aostr=0.8&aorad=40&aobias=0.05&aonear=1&aofar=4&aocol=c080a0&aocore=1&bloom=0.35&bloomr=0.5&bloomt=0.35&ab=4&vig=0.05&grain=0.03&dith=1&aces=1&expo=1&fxaa=1",
        ),
        block: None,
    },
    Preset {
        name: "Acrylic",
        url: Some(
            "trans=1&onrgh=0.45&onmet=0&env=studio&envi=1&term=off&wire=0&dbg=off&dbgs=1&onmap=organic&onrm=0&otex=1&otint=ff2080&oalb=0&ospec=1&sss=0.7&scrn=0&sky=c8c8cc&gnd=707078&inrgh=0.6&inmet=0&inmap=organic&inrm=0&intex=1&inalb=1&inspec=0.5&insss=0.8&inscrn=0&intint=6030d0&corelv=110&oabs=ff3a90&thick=1.2&refr=0.3&disp=0.3&iblur=5&scat=1.2&dens=2.5&rim=1.2&refl=0.25&gloss=0&indens=1.8&farwall=1&aostr=1&aorad=40&aobias=0.05&aonear=1&aofar=4&aocol=806070&aocore=1&bloom=0.35&bloomr=0.5&bloomt=0.35&ab=4&vig=0.15&grain=0.03&dith=1&aces=1&expo=1&fxaa=1",
        ),
        block: None,
    },
    Preset {
        name: "Pastel",
        url: Some(
            "trans=0.8&onrgh=0.6&onmet=0&env=studio&envi=1&term=off&wire=0&dbg=off&dbgs=1&onmap=organic&onrm=0&otex=1&otint=8a50ff&oalb=1&ospec=1&sss=1&scrn=0&sky=ffe0d0&gnd=f0b8a0&inrgh=0.9&inmet=0&inmap=organic&inrm=0&intex=1&inalb=1&inspec=0.2&insss=1&inscrn=0&intint=ff8a60&corelv=100&oabs=9a70ff&thick=1.2&refr=0.2&disp=0.3&iblur=9&scat=2&dens=3&rim=0.8&refl=0.15&gloss=0&indens=1.8&farwall=1&aostr=0.6&aorad=40&aobias=0.05&aonear=1&aofar=4&aocol=7070b0&aocore=1&bloom=0.4&bloomr=0.8&bloomt=0.35&ab=4&vig=0.05&grain=0.03&dith=1&aces=1&expo=1&fxaa=1",
        ),
        block: None,
    },
    Preset {
        name: "Mint",
        url: Some(
            "trans=1&onrgh=0.4&onmet=0&env=studio&envi=1&term=off&wire=0&dbg=off&dbgs=1&onmap=organic&onrm=0&otex=1&otint=6ab8a0&oalb=0&ospec=1&sss=0.3&scrn=0&sky=eef6f2&gnd=a8d0c0&inrgh=0.4&inmet=0&inmap=organic&inrm=0&intex=1&inalb=1&inspec=0.5&insss=0.3&inscrn=0&intint=4a8a74&corelv=110&oabs=a8e0cc&thick=1.2&refr=0.3&disp=0.1&iblur=6&scat=1.2&dens=2&rim=1.2&refl=0.3&gloss=0&indens=1.8&farwall=1&aostr=0.8&aorad=40&aobias=0.05&aonear=1&aofar=4&aocol=5a7a70&aocore=1&bloom=0.25&bloomr=0.5&bloomt=0.35&ab=4&vig=0.05&grain=0.03&dith=1&aces=1&expo=1&fxaa=1",
        ),
        block: None,
    },
    Preset {
        name: "Sherbet",
        url: Some(
            "trans=0.85&onrgh=0.3&onmet=0&env=studio&envi=1&term=off&wire=0&dbg=off&dbgs=1&onmap=crinkle&onrm=0.15&otex=6&otint=ff8a20&oalb=1&ospec=1&sss=1&scrn=0&sky=c8bcd4&gnd=e8b4a4&inrgh=0.4&inmet=0&inmap=organic&inrm=0&intex=1&inalb=1&inspec=0.5&insss=0.5&inscrn=0&intint=0a6a70&corelv=120&oabs=ff9a30&thick=1.2&refr=0.3&disp=0.2&iblur=4&scat=1&dens=3&rim=1.2&refl=0.25&gloss=0&indens=1.8&farwall=1&aostr=0.8&aorad=40&aobias=0.05&aonear=1&aofar=4&aocol=806060&aocore=1&bloom=0.35&bloomr=0.5&bloomt=0.35&ab=4&vig=0.2&grain=0.03&dith=1&aces=1&expo=1&fxaa=1",
        ),
        block: None,
    },
    Preset {
        name: "Nacre",
        url: Some(
            "trans=0.6&onrgh=0.1&onmet=0.3&env=studio&envi=1&term=off&wire=0&dbg=off&dbgs=1&onmap=ridges&onrm=0.2&otex=10&otint=ff6a20&oalb=1&ospec=1&sss=1&scrn=0&sky=f0c0a0&gnd=c05a20&inrgh=0.3&inmet=0&inmap=organic&inrm=0&intex=1&inalb=1&inspec=0.5&insss=0.8&inscrn=0&intint=ff7a30&corelv=150&oabs=ff9050&thick=1&refr=0.8&disp=1&iblur=1&scat=0.3&dens=1.5&rim=2.5&refl=0.3&gloss=0&indens=1.8&farwall=1&aostr=1&aorad=40&aobias=0.05&aonear=1&aofar=4&aocol=903a10&aocore=1&bloom=0.35&bloomr=0.5&bloomt=0.35&ab=4&vig=0.15&grain=0.03&dith=1&aces=1&expo=1&fxaa=1",
        ),
        block: None,
    },
    Preset {
        name: "Smoke",
        url: Some(
            "trans=1&onrgh=0.01&onmet=0&env=studio&envi=1.5&term=off&wire=0&dbg=off&dbgs=1&onmap=organic&onrm=0&otex=1&otint=c0a080&oalb=0&ospec=1&sss=0.15&scrn=0&sky=5a6878&gnd=0c1016&inrgh=0.5&inmet=0&inmap=organic&inrm=0&intex=1&inalb=1&inspec=0.3&insss=0.2&inscrn=0&intint=6a707c&corelv=150&oabs=a8b0c0&thick=1&refr=0.6&disp=0.15&iblur=0.3&scat=0.1&dens=1.2&rim=1.8&refl=0.5&gloss=0&indens=1.8&farwall=1&aostr=1.5&aorad=40&aobias=0.05&aonear=1&aofar=4&aocol=05070a&aocore=1&bloom=0.2&bloomr=0.5&bloomt=0.35&ab=4&vig=0.3&grain=0.03&dith=1&aces=1&expo=1&fxaa=1",
        ),
        block: None,
    },
    Preset {
        name: "Glow",
        url: Some(
            "trans=1&onrgh=0.5&onmet=0&env=studio&envi=1&term=off&wire=0&dbg=off&dbgs=1&onmap=organic&onrm=0&otex=1&otint=ff6000&oalb=0&ospec=1&sss=1&scrn=0&sky=8a949c&gnd=5a6068&inrgh=0.8&inmet=0&inmap=organic&inrm=0&intex=1&inalb=1&inspec=0.5&insss=1&inscrn=0&intint=ffa070&corelv=110&oabs=ffb080&thick=1.2&refr=0.2&disp=0.1&iblur=8&scat=2&dens=1.5&rim=1.8&refl=0.2&gloss=0&indens=1.8&farwall=1&aostr=0.8&aorad=40&aobias=0.05&aonear=1&aofar=4&aocol=403028&aocore=1&bloom=0.6&bloomr=0.5&bloomt=0.25&ab=4&vig=0.25&grain=0.03&dith=1&aces=1&expo=1&fxaa=1",
        ),
        block: None,
    },
    Preset {
        name: "Violet",
        url: Some(
            "trans=1&onrgh=0.02&onmet=0&env=studio&envi=1&term=off&wire=0&dbg=off&dbgs=1&onmap=organic&onrm=0&otex=1&otint=e030c0&oalb=0&ospec=1&sss=0.8&scrn=0&sky=f0e8ff&gnd=a898d8&inrgh=0.2&inmet=0&inmap=organic&inrm=0&intex=1&inalb=1&inspec=1&insss=1&inscrn=0&intint=3060ff&corelv=115&oabs=5a9aff&thick=1.2&refr=0.7&disp=0.5&iblur=0.5&scat=0.2&dens=1.5&rim=1.6&refl=0.3&gloss=0&indens=1.8&farwall=1&aostr=0.8&aorad=40&aobias=0.05&aonear=1&aofar=4&aocol=6050a0&aocore=1&bloom=0.3&bloomr=0.5&bloomt=0.35&ab=4&vig=0.1&grain=0.03&dith=1&aces=1&expo=1&fxaa=1",
        ),
        block: None,
    },
    Preset {
        name: "Pearl",
        url: Some(
            "trans=0.25&onrgh=0.05&onmet=0.6&env=studio&envi=1.4&term=off&wire=0&dbg=off&dbgs=1&onmap=organic&onrm=0&otex=1&otint=30c8f0&oalb=1&ospec=1&sss=0.5&scrn=0&sky=eef4f8&gnd=8898b0&inrgh=0.2&inmet=0&inmap=organic&inrm=0&intex=1&inalb=1&inspec=0.5&insss=1&inscrn=0&intint=e030e0&corelv=100&oabs=d040ff&thick=1&refr=0.8&disp=1&iblur=0.5&scat=0.2&dens=1.5&rim=1.8&refl=0.3&gloss=0&indens=1.8&farwall=1&aostr=1&aorad=40&aobias=0.05&aonear=1&aofar=4&aocol=506070&aocore=1&bloom=0.3&bloomr=0.5&bloomt=0.8&ab=4&vig=0.1&grain=0.03&dith=1&aces=1&expo=1.05&fxaa=1",
        ),
        block: None,
    },
    Preset {
        name: "Holo",
        url: Some(
            "trans=0.6&onrgh=0.25&onmet=0.4&env=studio&envi=1.1&term=off&wire=0&dbg=off&dbgs=1&onmap=organic&onrm=0&otex=1&otint=a070ff&oalb=1&ospec=1&sss=1&scrn=0&sky=e8e0ff&gnd=b8a8e8&inrgh=0.4&inmet=0&inmap=organic&inrm=0&intex=1&inalb=1&inspec=0.5&insss=1&inscrn=0&intint=40a0ff&corelv=110&oabs=80a8ff&thick=1&refr=0.5&disp=1&iblur=4&scat=1&dens=2.5&rim=1.8&refl=0.3&gloss=0&indens=1.8&farwall=1&aostr=0.5&aorad=40&aobias=0.05&aonear=1&aofar=4&aocol=9090c0&aocore=1&bloom=0.4&bloomr=0.5&bloomt=0.35&ab=4&vig=0&grain=0.03&dith=1&aces=1&expo=1.1&fxaa=1",
        ),
        block: None,
    },
    Preset {
        name: "Candyfloss",
        url: Some(
            "trans=0.6&onrgh=0.03&onmet=0.5&env=studio&envi=1.1&term=off&wire=0&dbg=off&dbgs=1&onmap=organic&onrm=0&otex=1&otint=3a80ff&oalb=1&ospec=1&sss=0.6&scrn=0&sky=ffe0f0&gnd=a8c0f0&inrgh=0.2&inmet=0&inmap=organic&inrm=0&intex=1&inalb=1&inspec=0.5&insss=1&inscrn=0&intint=ff30e0&corelv=100&oabs=a060ff&thick=1&refr=0.6&disp=1&iblur=1&scat=0.3&dens=3&rim=1.6&refl=0.3&gloss=0&indens=1.8&farwall=1&aostr=0.6&aorad=40&aobias=0.05&aonear=1&aofar=4&aocol=8070b0&aocore=1&bloom=0.3&bloomr=0.5&bloomt=0.6&ab=4&vig=0.05&grain=0.03&dith=1&aces=1&expo=1.05&fxaa=1",
        ),
        block: None,
    },
    Preset {
        name: "Cloud",
        url: Some(
            "trans=0.8&onrgh=0.6&onmet=0&env=studio&envi=1&term=off&wire=0&dbg=off&dbgs=1&onmap=organic&onrm=0&otex=1&otint=ffd8b0&oalb=0.3&ospec=1&sss=0.4&scrn=0&sky=a8c8ec&gnd=3a78c0&inrgh=0.8&inmet=0&inmap=organic&inrm=0&intex=1&inalb=1&inspec=0.5&insss=0.3&inscrn=0&intint=d87080&corelv=95&oabs=fff0e0&thick=1.2&refr=0.2&disp=0.1&iblur=6&scat=1.2&dens=0.5&rim=1&refl=0.2&gloss=0&indens=1.8&farwall=1&aostr=1.8&aorad=40&aobias=0.05&aonear=1&aofar=4&aocol=305070&aocore=1&bloom=0.2&bloomr=0.5&bloomt=0.35&ab=4&vig=0.2&grain=0.03&dith=1&aces=1&expo=1&fxaa=1",
        ),
        block: None,
    },
    Preset {
        name: "Foil Frost",
        url: Some(
            "trans=0.8&onrgh=0.3&onmet=0.3&env=studio&envi=1&term=off&wire=0&dbg=off&dbgs=1&onmap=crumple&onrm=1&otex=8&otint=d0c8f0&oalb=0.3&ospec=1&sss=0.3&scrn=0&sky=a8a8c0&gnd=9898b4&inrgh=0.6&inmet=0&inmap=organic&inrm=0&intex=1&inalb=1&inspec=0.5&insss=1&inscrn=0&intint=ff5a70&corelv=95&oabs=c0a8ff&thick=1.2&refr=0.3&disp=0.2&iblur=3&scat=1&dens=1&rim=1.2&refl=0.3&gloss=0&indens=1.8&farwall=1&aostr=1.2&aorad=40&aobias=0.05&aonear=1&aofar=4&aocol=403060&aocore=1&bloom=0.3&bloomr=0.5&bloomt=0.35&ab=4&vig=0.1&grain=0.03&dith=1&aces=1&expo=1&fxaa=1",
        ),
        block: None,
    },
    Preset {
        name: "Grape",
        url: Some(
            "trans=0.35&onrgh=0.04&onmet=0&env=studio&envi=1&term=off&wire=0&dbg=off&dbgs=1&onmap=organic&onrm=0&otex=1&otint=4a58f0&oalb=1&ospec=1&sss=0.8&scrn=0&sky=e8e8ff&gnd=9090d8&inrgh=0.3&inmet=0&inmap=organic&inrm=0&intex=1&inalb=1&inspec=0.5&insss=1&inscrn=0&intint=b040e0&corelv=110&oabs=4050ff&thick=1.2&refr=0.4&disp=0.3&iblur=1&scat=0.3&dens=4&rim=1.5&refl=0.2&gloss=0&indens=1.8&farwall=1&aostr=1.5&aorad=40&aobias=0.05&aonear=1&aofar=4&aocol=2020a0&aocore=1&bloom=0.3&bloomr=0.5&bloomt=0.35&ab=4&vig=0&grain=0.03&dith=1&aces=1&expo=1&fxaa=1",
        ),
        block: None,
    },
    Preset {
        name: "Pebble",
        url: Some(
            "trans=0.25&onrgh=0.35&onmet=0&env=studio&envi=1&term=off&wire=0&dbg=off&dbgs=1&onmap=crinkle&onrm=1&otex=8&otint=10a8ff&oalb=1&ospec=1&sss=0.8&scrn=0&sky=f0e6d8&gnd=c8b090&inrgh=0.4&inmet=0&inmap=organic&inrm=0&intex=1&inalb=1&inspec=0.5&insss=1&inscrn=0&intint=0070e0&corelv=110&oabs=0098ff&thick=1.2&refr=0.3&disp=0.1&iblur=2&scat=0.5&dens=4.5&rim=0.8&refl=0.05&gloss=0&indens=1.8&farwall=1&aostr=1.4&aorad=40&aobias=0.05&aonear=1&aofar=4&aocol=082060&aocore=1&bloom=0.2&bloomr=0.5&bloomt=0.35&ab=4&vig=0&grain=0.03&dith=1&aces=1&expo=1&fxaa=1",
        ),
        block: None,
    },
    Preset {
        name: "Halo",
        url: Some(
            "trans=1&onrgh=0.5&onmet=0&env=studio&envi=1&term=off&wire=0&dbg=off&dbgs=1&onmap=organic&onrm=0&otex=1&otint=40b080&oalb=0&ospec=1&sss=0.8&scrn=0&sky=f0f0e0&gnd=b8c0a0&inrgh=0.9&inmet=0&inmap=organic&inrm=0&intex=1&inalb=1&inspec=0.5&insss=1&inscrn=0&intint=ffc010&corelv=100&oabs=40a078&thick=1.2&refr=0.2&disp=0.8&iblur=6&scat=1.5&dens=3&rim=0.8&refl=0.1&gloss=0&indens=1.8&farwall=1&aostr=1&aorad=40&aobias=0.05&aonear=1&aofar=4&aocol=404850&aocore=1&bloom=0.5&bloomr=0.8&bloomt=0.35&ab=4&vig=0.1&grain=0.03&dith=1&aces=1&expo=1&fxaa=1",
        ),
        block: None,
    },
    Preset {
        name: "Haze",
        url: Some(
            "trans=1&onrgh=0.6&onmet=0&env=studio&envi=1&term=off&wire=0&dbg=off&dbgs=1&onmap=organic&onrm=0&otex=1&otint=70c8ff&oalb=0&ospec=1&sss=0.8&scrn=0&sky=e0f0ff&gnd=90c0f0&inrgh=0.9&inmet=0&inmap=organic&inrm=0&intex=1&inalb=1&inspec=0.5&insss=1&inscrn=0&intint=0080ff&corelv=88&oabs=40a8ff&thick=1.2&refr=0.2&disp=0.2&iblur=8&scat=1.5&dens=3&rim=0.6&refl=0.1&gloss=0&indens=1.8&farwall=1&aostr=0.3&aorad=40&aobias=0.05&aonear=1&aofar=4&aocol=8090c0&aocore=1&bloom=0.4&bloomr=0.8&bloomt=0.35&ab=4&vig=0&grain=0.03&dith=1&aces=1&expo=1.1&fxaa=1",
        ),
        block: None,
    },
    Preset {
        name: "Molecule",
        url: Some(
            "trans=0.85&onrgh=0.1&onmet=0&env=studio&envi=1&term=off&wire=0&dbg=off&dbgs=1&onmap=organic&onrm=0&otex=1&otint=30c8e8&oalb=0.8&ospec=1&sss=1&scrn=0&sky=8ad0d8&gnd=2a7888&inrgh=0.1&inmet=0&inmap=organic&inrm=0&intex=1&inalb=1&inspec=1&insss=1&inscrn=0&intint=2040e0&corelv=125&oabs=60d0f0&thick=1.2&refr=0.3&disp=0.2&iblur=2&scat=0.5&dens=2.5&rim=1.3&refl=0.2&gloss=0&indens=1.8&farwall=1&aostr=1&aorad=40&aobias=0.05&aonear=1&aofar=4&aocol=5050b0&aocore=1&bloom=0.3&bloomr=0.5&bloomt=0.35&ab=4&vig=0&grain=0.03&dith=1&aces=1&expo=1&fxaa=1",
        ),
        block: None,
    },
    Preset {
        name: "Flesh (Legacy)",
        url: None,
        block: Some(BlockPreset {
            normal_map: Some(2),
            normal_scale: Some(1.0),
            tex_scale: Some(5.0),
            use_sss: Some(1.0),
            use_screen: Some(0.0),
            color: Some([181.0 / 255.0, 65.0 / 255.0, 52.0 / 255.0]),
            ground: Some([181.0 / 255.0, 65.0 / 255.0, 52.0 / 255.0]),
            sky: Some([1.0, 145.0 / 255.0, 132.0 / 255.0]),
            transmission: Some(0.0),
            inside_color: Some([1.0, 92.0 / 255.0, 73.0 / 255.0]),
            ..BlockPreset::EMPTY
        }),
    },
    Preset {
        name: "Carbon (Legacy)",
        url: None,
        block: Some(BlockPreset {
            normal_map: Some(7),
            normal_scale: Some(1.0),
            tex_scale: Some(10.0),
            use_sss: Some(0.0),
            use_screen: Some(1.0),
            color: Some([0.0, 0.0, 0.0]),
            ground: Some([36.0 / 255.0, 70.0 / 255.0, 106.0 / 255.0]),
            sky: Some([116.0 / 255.0, 150.0 / 255.0, 186.0 / 255.0]),
            transmission: Some(0.0),
            inside_color: Some([87.0 / 255.0, 168.0 / 255.0, 1.0]),
            ..BlockPreset::EMPTY
        }),
    },
    Preset {
        name: "Amoeba (Legacy)",
        url: None,
        block: Some(BlockPreset {
            normal_map: Some(0),
            normal_scale: Some(0.26),
            tex_scale: Some(10.0),
            use_sss: Some(0.15),
            use_screen: Some(0.0),
            color: Some([18.0 / 255.0, 72.0 / 255.0, 85.0 / 255.0]),
            ground: Some([18.0 / 255.0, 72.0 / 255.0, 85.0 / 255.0]),
            sky: Some([98.0 / 255.0, 152.0 / 255.0, 165.0 / 255.0]),
            roughness: Some(0.08),
            transmission: Some(0.63),
            transmission_tint: Some([130.0 / 255.0, 225.0 / 255.0, 195.0 / 255.0]),
            core_isolation: Some(130.0),
            thickness: Some(0.94),
            refraction: Some(0.35),
            dispersion: Some(0.23),
            blur_strength: Some(9.2),
            density: Some(1.5),
            fresnel: Some(1.0),
            backdrop_mix: Some(0.65),
            inside_roughness: Some(0.2),
            inside_normal_scale: Some(0.8),
            inside_tex_scale: Some(14.0),
            inside_use_sss: Some(0.4),
            inside_color: Some([60.0 / 255.0, 223.0 / 255.0, 1.0]),
            ..BlockPreset::EMPTY
        }),
    },
];

/// Find a preset by name, case-insensitively; a saved link may name a block
/// preset by its pre-"(Legacy)" name (`presets.js: findPreset`).
pub fn find_preset(name: &str) -> Option<usize> {
    let wanted = name.to_lowercase();
    PRESETS.iter().position(|preset| {
        let own = preset.name.to_lowercase();
        own == wanted || own == format!("{wanted} (legacy)")
    })
}

/// Parse a `rrggbb` colour into 0..1 components.
pub fn parse_hex(raw: &str) -> Option<[f32; 3]> {
    if raw.len() < 6 {
        return None;
    }
    let channel = |range: std::ops::Range<usize>| -> Option<f32> {
        u8::from_str_radix(raw.get(range)?, 16)
            .ok()
            .map(|value| value as f32 / 255.0)
    };
    Some([channel(0..2)?, channel(2..4)?, channel(4..6)?])
}

impl Look {
    /// Apply preset `index`: reset, then the preset's fields (a URL, or a block
    /// preset's literals). Geometry fields stay untouched, like the reference's
    /// `applyPreset`.
    pub fn apply_preset(&mut self, index: usize) {
        let Some(preset) = PRESETS.get(index) else {
            return;
        };
        *self = Self::default();
        if let Some(url) = preset.url {
            // `linkBase`: a `mat` naming a link preset is dropped (the merged
            // defaults are this reset state), or selecting Iris would re-enter
            // itself.
            let fields = parse_fields(url);
            let names_block = fields
                .iter()
                .find(|(key, _)| key == "mat")
                .and_then(|(_, value)| find_preset(value))
                .map(|index| PRESETS[index].url.is_none())
                .unwrap_or(false);
            if names_block {
                self.apply_url(url, true);
            } else {
                let without_mat: String = fields
                    .iter()
                    .filter(|(key, _)| key != "mat")
                    .map(|(key, value)| format!("{key}={value}"))
                    .collect::<Vec<_>>()
                    .join("&");
                self.apply_url(&without_mat, true);
            }
        } else if let Some(block) = &preset.block {
            self.apply_block(block);
        }
    }

    /// Apply a block preset's literal fields (`applyPreset`'s non-URL arm).
    fn apply_block(&mut self, block: &BlockPreset) {
        if let Some(value) = block.normal_map {
            self.outer.normal_map = value;
        }
        if let Some(value) = block.normal_scale {
            self.outer.normal_scale = value;
        }
        if let Some(value) = block.tex_scale {
            self.outer.tex_scale = value;
        }
        if let Some(value) = block.use_sss {
            self.outer.use_sss = value;
        }
        if let Some(value) = block.use_screen {
            self.outer.use_screen = value;
        }
        if let Some(value) = block.roughness {
            self.outer.roughness = value;
        }
        if let Some(value) = block.metalness {
            self.outer.metalness = value;
        }
        if let Some(value) = block.color {
            self.outer.color = value;
        }
        if let Some(value) = block.ground {
            self.background.ground = value;
        }
        if let Some(value) = block.sky {
            self.background.sky = value;
        }
        if let Some(value) = block.transmission {
            self.outer.transmission = value;
        }
        if let Some(value) = block.transmission_tint {
            self.outer.absorption = value;
        }
        if let Some(value) = block.core_isolation {
            self.core_isolation = value;
        }
        if let Some(value) = block.thickness {
            self.outer.thickness = value;
        }
        if let Some(value) = block.refraction {
            self.outer.refraction = value;
        }
        if let Some(value) = block.dispersion {
            self.outer.dispersion = value;
        }
        if let Some(value) = block.blur_strength {
            self.outer.blur_strength = value;
        }
        if let Some(value) = block.density {
            self.outer.density = value;
        }
        if let Some(value) = block.fresnel {
            self.outer.fresnel = value;
        }
        if let Some(value) = block.backdrop_mix {
            self.outer.backdrop_mix = value;
        }
        if let Some(value) = block.inside_color {
            self.core.color = value;
        }
        if let Some(value) = block.inside_roughness {
            self.core.roughness = value;
        }
        if let Some(value) = block.inside_normal_scale {
            self.core.normal_scale = value;
        }
        if let Some(value) = block.inside_tex_scale {
            self.core.tex_scale = value;
        }
        if let Some(value) = block.inside_use_sss {
            self.core.use_sss = value;
        }
    }

    /// Apply URL-encoded fields in schema order (`urlState.js: apply`).
    ///
    /// `keep_geometry` mirrors the `{ keep: GEOMETRY_FIELDS }` option preset
    /// selection passes; reading a link passes `false`.
    pub fn apply_url(&mut self, url: &str, keep_geometry: bool) {
        let fields = parse_fields(url);
        for key in SCHEMA_ORDER {
            if keep_geometry && GEOMETRY_FIELDS.contains(key) {
                continue;
            }
            let Some(value) = fields
                .iter()
                .find(|(field, _)| field == key)
                .map(|(_, value)| value.as_str())
            else {
                continue;
            };
            self.set_field(key, value);
        }
    }

    /// Apply one schema field; unknown keys (the debug views) are ignored.
    fn set_field(&mut self, key: &str, value: &str) {
        let number = || value.parse::<f32>().ok().filter(|v| v.is_finite());
        let flag = || value == "1" || value == "true";
        match key {
            "mat" => {
                if let Some(index) = find_preset(value) {
                    self.apply_preset(index);
                }
            }
            "trans" => self.outer.transmission = number().unwrap_or(self.outer.transmission),
            "res" => self.resolution = number().unwrap_or(self.resolution),
            "cres" => self.core_resolution = number().unwrap_or(self.core_resolution),
            "blobson" => self.blobs_on = flag(),
            "blobs" => self.num_blobs = number().unwrap_or(self.num_blobs),
            "iso" => self.isolation = number().unwrap_or(self.isolation),
            "speed" => self.speed = number().unwrap_or(self.speed),
            "motion" => self.motion = motion_index(value),
            "smooth" => self.smoothing = number().unwrap_or(self.smoothing),
            "shape" => self.shape = crate::point10::scenes::bumpy::shapes::shape_index(value),
            "ssize" => self.shape_size = number().unwrap_or(self.shape_size),
            "sthick" => self.shape_thickness = number().unwrap_or(self.shape_thickness),
            "sround" => self.shape_rounding = number().unwrap_or(self.shape_rounding),
            "sheight" => self.shape_height = number().unwrap_or(self.shape_height),
            "swidth" => self.shape_width = number().unwrap_or(self.shape_width),
            "sangle" => self.shape_angle = number().unwrap_or(self.shape_angle),
            "twx" => self.axis_twist[0] = number().unwrap_or(self.axis_twist[0]),
            "twy" => self.axis_twist[1] = number().unwrap_or(self.axis_twist[1]),
            "twz" => self.axis_twist[2] = number().unwrap_or(self.axis_twist[2]),
            "onrgh" => self.outer.roughness = number().unwrap_or(self.outer.roughness),
            "onmet" => self.outer.metalness = number().unwrap_or(self.outer.metalness),
            "env" => {
                if let Some(index) = ENVIRONMENTS.iter().position(|name| *name == value) {
                    self.environment = index;
                }
            }
            "envi" => self.env_intensity = number().unwrap_or(self.env_intensity),
            "wire" => self.wireframe = flag(),
            "onmap" => {
                if let Some(index) = NORMAL_MAPS.iter().position(|(name, _)| *name == value) {
                    self.outer.normal_map = index;
                }
            }
            "onrm" => self.outer.normal_scale = number().unwrap_or(self.outer.normal_scale),
            "otex" => self.outer.tex_scale = number().unwrap_or(self.outer.tex_scale),
            "otint" => self.outer.color = parse_hex(value).unwrap_or(self.outer.color),
            "oalb" => self.outer.tint = number().unwrap_or(self.outer.tint),
            "ospec" => self.outer.specular = number().unwrap_or(self.outer.specular),
            "sss" => self.outer.use_sss = number().unwrap_or(self.outer.use_sss),
            "scrn" => self.outer.use_screen = number().unwrap_or(self.outer.use_screen),
            "sky" => self.background.sky = parse_hex(value).unwrap_or(self.background.sky),
            "gnd" => self.background.ground = parse_hex(value).unwrap_or(self.background.ground),
            "inrgh" => self.core.roughness = number().unwrap_or(self.core.roughness),
            "inmet" => self.core.metalness = number().unwrap_or(self.core.metalness),
            "inmap" => {
                if let Some(index) = NORMAL_MAPS.iter().position(|(name, _)| *name == value) {
                    self.core.normal_map = index;
                }
            }
            "inrm" => self.core.normal_scale = number().unwrap_or(self.core.normal_scale),
            "intex" => self.core.tex_scale = number().unwrap_or(self.core.tex_scale),
            "inalb" => self.core.tint = number().unwrap_or(self.core.tint),
            "inspec" => self.core.specular = number().unwrap_or(self.core.specular),
            "insss" => self.core.use_sss = number().unwrap_or(self.core.use_sss),
            "inscrn" => self.core.use_screen = number().unwrap_or(self.core.use_screen),
            "intint" => self.core.color = parse_hex(value).unwrap_or(self.core.color),
            "corelv" => self.core_isolation = number().unwrap_or(self.core_isolation),
            "oabs" => self.outer.absorption = parse_hex(value).unwrap_or(self.outer.absorption),
            "thick" => self.outer.thickness = number().unwrap_or(self.outer.thickness),
            "refr" => self.outer.refraction = number().unwrap_or(self.outer.refraction),
            "disp" => self.outer.dispersion = number().unwrap_or(self.outer.dispersion),
            "iblur" => self.outer.blur_strength = number().unwrap_or(self.outer.blur_strength),
            "scat" => self.outer.scatter = number().unwrap_or(self.outer.scatter),
            "dens" => self.outer.density = number().unwrap_or(self.outer.density),
            "rim" => self.outer.fresnel = number().unwrap_or(self.outer.fresnel),
            "refl" => self.outer.backdrop_mix = number().unwrap_or(self.outer.backdrop_mix),
            "gloss" => self.outer.gloss = number().unwrap_or(self.outer.gloss),
            "indens" => self.core.density = number().unwrap_or(self.core.density),
            "farwall" => self.far_wall = flag(),
            "aostr" => self.ao.strength = number().unwrap_or(self.ao.strength),
            "aorad" => self.ao.radius = number().unwrap_or(self.ao.radius),
            "aobias" => self.ao.bias = number().unwrap_or(self.ao.bias),
            "aonear" => self.ao.attenuation[0] = number().unwrap_or(self.ao.attenuation[0]),
            "aofar" => self.ao.attenuation[1] = number().unwrap_or(self.ao.attenuation[1]),
            "aocol" => self.ao.color = parse_hex(value).unwrap_or(self.ao.color),
            "aocore" => self.core_occlusion = flag(),
            "bloom" => self.post.bloom = number().unwrap_or(self.post.bloom),
            "bloomr" => self.post.bloom_radius = number().unwrap_or(self.post.bloom_radius),
            "bloomt" => self.post.bloom_threshold = number().unwrap_or(self.post.bloom_threshold),
            "ab" => self.post.aberration = number().unwrap_or(self.post.aberration),
            "vig" => self.post.vignette = number().unwrap_or(self.post.vignette),
            "grain" => self.post.grain = number().unwrap_or(self.post.grain),
            "dith" => self.post.dither = number().unwrap_or(self.post.dither),
            "aces" => self.post.tone_mapping = flag(),
            "expo" => self.post.exposure = number().unwrap_or(self.post.exposure),
            "fxaa" => self.post.fxaa = flag(),
            // `term` and `dbg` are view-only toggles; the scene has no debug views.
            _ => {}
        }
    }
}

/// Parse `a=1&b=2` into pairs, keeping the first occurrence like
/// `URLSearchParams.get`.
pub fn parse_fields(url: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for pair in url
        .trim_start_matches('#')
        .trim_start_matches('?')
        .split('&')
    {
        if pair.is_empty() {
            continue;
        }
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        let key = percent_decode(key);
        if out.iter().any(|(existing, _)| *existing == key) {
            continue;
        }
        out.push((key, percent_decode(value)));
    }
    out
}

fn percent_decode(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
                if let Ok(value) = u8::from_str_radix(hex, 16) {
                    out.push(value);
                    i += 3;
                    continue;
                }
                out.push(bytes[i]);
                i += 1;
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            byte => {
                out.push(byte);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blood_ice_is_the_default_look() {
        let mut look = Look::default();
        let index = find_preset("Blood Ice").expect("Blood Ice");
        look.apply_preset(index);
        assert!((look.outer.transmission - 1.0).abs() < 1e-6);
        assert!((look.outer.roughness - 0.0).abs() < 1e-6);
        assert!((look.outer.blur_strength - 12.4).abs() < 1e-5);
        assert!((look.outer.fresnel - 1.16).abs() < 1e-5);
        assert!((look.outer.backdrop_mix - 1.0).abs() < 1e-6);
        // otint=ffcccc
        assert_eq!(
            look.outer.color,
            [1.0, 0xcc as f32 / 255.0, 0xcc as f32 / 255.0]
        );
        assert_eq!(
            look.background.sky,
            [
                0xff as f32 / 255.0,
                0x91 as f32 / 255.0,
                0x84 as f32 / 255.0
            ]
        );
        assert_eq!(look.ao.color, [6.0 / 255.0, 7.0 / 255.0, 11.0 / 255.0]);
        // Geometry is not part of a preset application.
        assert_eq!(look.resolution, 50.0);
        assert_eq!(look.shape, 0);
    }

    #[test]
    fn preset_selection_starts_from_defaults() {
        let mut look = Look::default();
        look.outer.roughness = 0.9;
        look.outer.color = [1.0, 0.0, 0.0];
        look.apply_preset(find_preset("Lagoon").unwrap());
        // Lagoon names every look field, so the previous values are gone.
        let mut fresh = Look::default();
        fresh.apply_preset(find_preset("Lagoon").unwrap());
        assert_eq!(look.outer, fresh.outer);
    }

    #[test]
    fn every_preset_applies_with_a_valid_base() {
        for (index, preset) in PRESETS.iter().enumerate() {
            let mut look = Look::default();
            look.apply_preset(index);
            assert!(look.outer.transmission.is_finite(), "{}", preset.name);
            if let Some(url) = preset.url {
                let fields = parse_fields(url);
                if let Some((_, mat)) = fields.iter().find(|(key, _)| key == "mat") {
                    assert!(
                        find_preset(mat).is_some(),
                        "{} names mat={mat}",
                        preset.name
                    );
                }
            }
        }
    }

    #[test]
    fn fifty_presets_and_six_environments() {
        assert_eq!(PRESETS.len(), 50);
        assert_eq!(ENVIRONMENTS.len(), 6);
        assert_eq!(NORMAL_MAPS.len(), 10);
    }

    #[test]
    fn parses_hex_and_fields() {
        assert_eq!(parse_hex("ff8000"), Some([1.0, 128.0 / 255.0, 0.0]));
        assert_eq!(parse_hex("xyz"), None);
        let fields = parse_fields("mat=Flesh%20(Legacy)&a=1&a=2");
        assert_eq!(fields[0], ("mat".to_string(), "Flesh (Legacy)".to_string()));
        assert_eq!(fields[1], ("a".to_string(), "1".to_string()));
    }
}
