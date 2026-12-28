//! Descriptive module tags for Gallery search and the module info window.
//!
//! Tags combine a small baseline (`scene`/`effect` plus the renderer kind) with
//! the module's own vocabulary:
//!
//! - ISF headers contribute `CATEGORIES`/`TAGS` (see
//!   [`crate::isf::props::IsfMeta::tags`]).
//! - Native modules get meaningful name tokens plus the curated extras below.
//!
//! Everything is lowercased and de-duplicated so the Gallery's case-insensitive
//! search and the editable chips show one spelling of each tag.

/// Words that identify the registration prefix or carry no search value.
const STOPWORDS: &[&str] = &[
    "point10", "point", "plane9", "plane", "modv", "acmx", "the", "and", "for", "with", "than",
    "into", "you", "its", "is", "are", "from", "though", "through", "2d", "3d", "fs", "st",
];

/// Extra, hand-picked tags for modules whose name alone undersells them.
fn curated(name: &str) -> &'static [&'static str] {
    match name {
        "Ball" => &["circle", "shape"],
        "Bands" => &["audio", "spectrum", "music"],
        "Bar" => &["audio", "spectrum", "equalizer"],
        "Waveform" | "Point10 Waveform" => &["audio", "oscilloscope", "wave"],
        "Webcam" => &["camera", "video", "live"],
        "Video" => &["video", "clip", "media"],
        "Texture 2D" => &["texture", "image", "source"],
        "Text" => &["typography", "font", "words"],
        "Counter" => &["numbers", "timer", "utility"],
        "Line" => &["geometry", "stroke", "shape"],
        "Polygon" => &["geometry", "shape", "polygon"],
        "Concentrics" => &["geometry", "circles", "pattern"],
        "Grid Stretch" => &["geometry", "grid", "warp"],
        "Plasma" => &["plasma", "retro", "colour"],
        "Fisheye" => &["lens", "distortion", "camera"],
        "Chromatic Abberation" => &["chromatic", "distortion", "glitch"],
        "MattiasCRT" => &["crt", "retro", "scanline"],
        "Pixelate" => &["pixel", "mosaic", "retro"],
        "Smear" => &["blur", "smear", "motion"],
        "X Drips" => &["drip", "paint", "fluid"],
        "Wobble" => &["wobble", "distortion", "warp"],
        "Bullet Hell" => &["game", "bullets", "retro"],
        "Tesseract" => &["hypercube", "geometry", "four-dimensional"],
        "Spore Grove" => &["mushroom", "spore", "biology", "organic"],
        "Point10 Mycelium" => &["mushroom", "mycelium", "fungus", "biology", "organic"],
        "Cyber Spore" => &["spore", "mushroom", "biology", "neon", "cyberpunk"],
        "Bumpy Metaballs" => &["metaball", "blob", "fluid", "organic"],
        "Caustic Observatory" | "Caustic Observatory 3D" => &["caustic", "water", "light"],
        "Plane9 Sun" => &["sun", "space", "star"],
        "Plane9 Earth" => &["earth", "planet", "space"],
        "Plane9 The Cave" => &["cave", "raymarch", "space"],
        "Plane9 Light Tunnel" => &["tunnel", "light", "space"],
        "Plane9 Relief Tunnel" => &["tunnel", "stone", "relief", "lighting"],
        "Point10 Water Ripple" => &["water", "ripple", "fluid"],
        "Ocean2" => &["ocean", "water", "particles", "foam", "fluid"],
        "Point10 Rolling Fire" | "Point10 Ball Of Fire" => &["fire", "flame", "heat"],
        "Point10 Smoke Room" => &["smoke", "haze", "atmosphere"],
        _ => &[],
    }
}

/// Trim tag strings, drop empty entries and remove case-insensitive
/// duplicates while keeping the first spelling.
pub fn normalise_tags<I, S>(tags: I) -> Vec<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut normalised: Vec<String> = Vec::new();
    for tag in tags {
        let tag = tag.as_ref().trim();
        if tag.is_empty() || normalised.iter().any(|seen| seen.eq_ignore_ascii_case(tag)) {
            continue;
        }
        normalised.push(tag.to_string());
    }
    normalised
}

/// Lowercase name words that make useful search tags.
pub fn name_tags(name: &str) -> Vec<String> {
    let mut tags = Vec::new();
    for word in name.split(|character: char| !character.is_alphanumeric()) {
        let mut word = word.to_ascii_lowercase();
        // `audio1`, `acme2`: a trailing version/index digit is not a tag word.
        let end = word
            .find(|character: char| character.is_ascii_digit())
            .unwrap_or(word.len());
        word.truncate(end);
        if word.len() < 3 || STOPWORDS.contains(&word.as_str()) {
            continue;
        }
        if !tags.iter().any(|seen| seen == &word) {
            tags.push(word);
        }
    }
    tags
}

/// The Gallery section a module belongs to.
pub const GALLERY_EFFECTS: &str = "effects";
/// The Gallery's 2D-generator section.
pub const GALLERY_TWO_D: &str = "2d-scenes";
/// The Gallery's 3D-generator section.
pub const GALLERY_THREE_D: &str = "3d-scenes";

/// Header/name tags that describe a three-dimensional generator.
const THREE_D_TAGS: &[&str] = &[
    "3d",
    "raymarch",
    "raymarching",
    "sdf",
    "volumetric",
    "kifs",
    "csg",
];

/// ISF generators whose 3D nature is not visible in their header or source
/// vocabulary (a height-map ocean and a volumetric fractal tunnel).
const THREE_D_ISF_GENERATORS: &[&str] = &["st_Ms2SD1.fs", "diatribes -water cavern mod"];

/// A 2D scene that mentions SDFs (the Windows XP window-trail glitch draws 2D
/// distance fields).
const TWO_D_ISF_GENERATORS: &[&str] = &["Not Responding"];

/// Strong source-level markers of a raymarched/3D shader.
const THREE_D_SOURCE_MARKERS: &[&str] = &[
    "raymarch",
    "raymarching",
    "ray marching",
    "sdsphere",
    "sdbox",
    "sdtorus",
    "smin(",
    "opsmoothunion",
    "map(vec3",
    "map (vec3",
    "vec3 cpos",
    "vec3 cdir",
    "vec3 ray",
    "heightmaptracing",
    "march(vec3",
    "march (vec3",
    "rayorigin",
    "raydir",
    "cameraorigin",
    "raydirection",
];

/// The Gallery section for an ISF module.
///
/// A declared `MODV_CATEGORY` wins. Otherwise a filter/transition is an
/// effect (it consumes the incoming canvas), while a generator is a 2D or 3D
/// generator. 3D is picked from the header tags (`3d`, `raymarch`, `sdf`, …),
/// strong source markers (`vec3 ro`, `sdSphere`, a `map(vec3 …)` SDF, …) or a
/// small curated exception list. Everything else is a 2D generator.
pub fn isf_gallery_category(
    name: &str,
    filter_type: &str,
    header_tags: &[String],
    fragment_source: &str,
    declared: Option<&str>,
) -> &'static str {
    if let Some(category) = declared {
        return match category {
            GALLERY_TWO_D => GALLERY_TWO_D,
            GALLERY_THREE_D => GALLERY_THREE_D,
            _ => GALLERY_EFFECTS,
        };
    }
    if matches!(filter_type, "filter" | "transition") {
        return GALLERY_EFFECTS;
    }
    if is_3d_isf_generator(name, header_tags, fragment_source) {
        GALLERY_THREE_D
    } else {
        GALLERY_TWO_D
    }
}

/// Every Gallery section an ISF module belongs to, primary section first.
///
/// [`isf_gallery_category`] picks the single primary section (a declared
/// `MODV_CATEGORY` wins), but consumption is observable behaviour too: a
/// filter or transition filed under a scene section because its header
/// declares one (Ponder Orb is a raymarched generator that also projects
/// the inherited Group canvas through its orb) belongs to `effects` as
/// well, because dragging it onto a Group behaves as an effect there.
/// Undeclared filters keep the single `effects` section.
pub fn isf_gallery_categories(
    name: &str,
    filter_type: &str,
    header_tags: &[String],
    fragment_source: &str,
    declared: Option<&str>,
) -> Vec<&'static str> {
    let primary = isf_gallery_category(name, filter_type, header_tags, fragment_source, declared);
    let mut categories = vec![primary];
    if matches!(filter_type, "filter" | "transition") && primary != GALLERY_EFFECTS {
        categories.push(GALLERY_EFFECTS);
    }
    categories
}

fn is_3d_isf_generator(name: &str, header_tags: &[String], fragment_source: &str) -> bool {
    if TWO_D_ISF_GENERATORS.contains(&name) {
        return false;
    }
    if THREE_D_ISF_GENERATORS.contains(&name) {
        return true;
    }
    if header_tags.iter().any(|tag| tag == "2d") {
        return false;
    }
    if header_tags
        .iter()
        .any(|tag| THREE_D_TAGS.contains(&tag.as_str()))
    {
        return true;
    }
    let source = fragment_source.to_ascii_lowercase();
    if THREE_D_SOURCE_MARKERS
        .iter()
        .any(|marker| source.contains(marker))
    {
        return true;
    }
    ["ro", "rd", "ori", "dir"]
        .iter()
        .any(|name| declares_vec3(&source, name))
}

/// Whether `source` declares a variable `vec3 <name>` (so `vec3 rosyorange`
/// does not match `ro`).
fn declares_vec3(source: &str, name: &str) -> bool {
    let needle = format!("vec3 {name}");
    let mut start = 0;
    while let Some(index) = source[start..].find(&needle) {
        let end = start + index + needle.len();
        let next = source[end..].chars().next();
        if !next.is_some_and(|character| character.is_ascii_alphanumeric() || character == '_') {
            return true;
        }
        start += index + 1;
    }
    false
}

/// Merge the renderer baseline, header tags, name words and curated extras.
pub fn module_tags(
    name: &str,
    kind: &str,
    category: Option<&str>,
    header_tags: &[String],
) -> Vec<String> {
    match category {
        Some(category) => module_tags_for_categories(name, kind, &[category], header_tags),
        None => module_tags_for_categories(name, kind, &[], header_tags),
    }
}

/// [`module_tags`] for a module filed under several Gallery sections: it
/// carries every section's baseline tag (`scene` and/or `effect`), in
/// section order, so Gallery search finds a hybrid module (a scene-declared
/// filter such as Ponder Orb) under either filing.
pub fn module_tags_for_categories(
    name: &str,
    kind: &str,
    categories: &[&str],
    header_tags: &[String],
) -> Vec<String> {
    let mut tags: Vec<String> = Vec::new();

    let mut baselines: Vec<&str> = Vec::new();
    for category in categories {
        let baseline = match *category {
            "effects" => "effect",
            "2d-scenes" | "3d-scenes" => "scene",
            _ => continue,
        };
        if !baselines.contains(&baseline) {
            baselines.push(baseline);
        }
    }
    if baselines.is_empty() {
        baselines.push(match kind {
            "2d" | "point10" | "milkdrop" => "scene",
            _ => "effect",
        });
    }
    for baseline in baselines {
        tags.push(baseline.to_string());
    }
    if !kind.is_empty() {
        tags.push(kind.to_string());
    }

    for tag in header_tags {
        let tag = tag.trim().to_lowercase();
        if !tag.is_empty() {
            tags.push(tag);
        }
    }
    tags.extend(name_tags(name));
    for tag in curated(name) {
        tags.push((*tag).to_string());
    }

    normalise_tags(tags)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relief_tunnel_gets_tunnel_and_stone_tags() {
        let tags = module_tags("Plane9 Relief Tunnel", "point10", Some("3d-scenes"), &[]);
        for expected in ["tunnel", "stone", "relief", "lighting", "scene", "point10"] {
            assert!(tags.iter().any(|tag| tag == expected), "{tags:?}");
        }
    }

    #[test]
    fn spore_grove_gets_biological_tags() {
        let tags = module_tags("Spore Grove", "point10", Some("3d-scenes"), &[]);
        for expected in [
            "mushroom", "spore", "biology", "organic", "scene", "point10",
        ] {
            assert!(tags.iter().any(|tag| tag == expected), "{tags:?}");
        }
    }

    #[test]
    fn ocean2_gets_water_and_particle_tags() {
        let tags = module_tags("Ocean2", "point10", Some("3d-scenes"), &[]);
        for expected in ["ocean", "water", "particles", "foam", "scene", "point10"] {
            assert!(tags.iter().any(|tag| tag == expected), "{tags:?}");
        }
    }

    #[test]
    fn name_words_skip_registration_prefixes_and_version_digits() {
        assert_eq!(name_tags("Plane9 3d Blocks"), vec!["blocks"]);
        assert_eq!(name_tags("Point10 Water Ripple"), vec!["water", "ripple"]);
        assert_eq!(name_tags("ACMX audio1"), vec!["audio"]);
        assert_eq!(name_tags("Ball"), vec!["ball"]);
    }

    #[test]
    fn header_tags_merge_without_duplicating_curated_tags() {
        let tags = module_tags(
            "Point10 Mycelium",
            "point10",
            Some("2d-scenes"),
            &["organic".to_string(), "Generator".to_string()],
        );
        assert_eq!(
            tags.iter()
                .filter(|tag| tag.eq_ignore_ascii_case("organic"))
                .count(),
            1,
            "{tags:?}"
        );
        assert!(tags.iter().any(|tag| tag == "generator"), "{tags:?}");
        assert!(tags.iter().any(|tag| tag == "mycelium"), "{tags:?}");
    }

    #[test]
    fn isf_generators_without_3d_signals_are_2d_scenes() {
        assert_eq!(
            isf_gallery_category("Gradient", "generator", &[], "void main() {}", None),
            GALLERY_TWO_D
        );
        assert_eq!(
            isf_gallery_category(
                "Gradient",
                "generator",
                &["generator".to_string()],
                "void main() {}",
                None
            ),
            GALLERY_TWO_D
        );
    }

    #[test]
    fn isf_3d_signals_pick_the_3d_section() {
        assert_eq!(
            isf_gallery_category(
                "Tunnel",
                "generator",
                &["generator".to_string(), "raymarch".to_string()],
                "void main() {}",
                None
            ),
            GALLERY_THREE_D
        );
        assert_eq!(
            isf_gallery_category(
                "Tunnel",
                "generator",
                &[],
                "vec3 ro = vec3(0.0); void main() {}",
                None
            ),
            GALLERY_THREE_D
        );
        assert_eq!(
            isf_gallery_category("st_Ms2SD1.fs", "generator", &[], "", None),
            GALLERY_THREE_D
        );
    }

    #[test]
    fn isf_filters_transitions_and_2d_tags_stay_out_of_the_3d_section() {
        assert_eq!(
            isf_gallery_category(
                "Warp",
                "filter",
                &["distortion".to_string()],
                "vec3 ro = vec3(0.0);",
                None
            ),
            GALLERY_EFFECTS
        );
        assert_eq!(
            isf_gallery_category("Wipe", "transition", &[], "vec3 ray;", None),
            GALLERY_EFFECTS
        );
        assert_eq!(
            isf_gallery_category(
                "Not Responding",
                "generator",
                &["generator".to_string(), "2d".to_string(), "sdf".to_string()],
                "float sdf(vec2 p) {}",
                None
            ),
            GALLERY_TWO_D
        );
    }

    #[test]
    fn isf_declared_category_wins() {
        assert_eq!(
            isf_gallery_category(
                "Flat",
                "generator",
                &["3d".to_string()],
                "vec3 ro;",
                Some(GALLERY_TWO_D)
            ),
            GALLERY_TWO_D
        );
        assert_eq!(
            isf_gallery_category("Warp", "filter", &[], "", Some(GALLERY_THREE_D)),
            GALLERY_THREE_D
        );
        assert_eq!(
            isf_gallery_category("Warp", "filter", &[], "", Some(GALLERY_EFFECTS)),
            GALLERY_EFFECTS
        );
    }

    #[test]
    fn isf_scene_declared_filter_is_both_effect_and_scene_section() {
        // Ponder Orb: a raymarched 3D generator (declared `3D Scenes`) that
        // also consumes the inherited canvas, so it behaves as an effect
        // when stacked in a Group. Both filings must survive.
        assert_eq!(
            isf_gallery_categories(
                "Ponder Orb",
                "filter",
                &["generator".to_string(), "raymarch".to_string()],
                "",
                Some(GALLERY_THREE_D),
            ),
            vec![GALLERY_THREE_D, GALLERY_EFFECTS]
        );
        // An undeclared filter is only an effect; an undeclared generator
        // only its scene section.
        assert_eq!(
            isf_gallery_categories("Warp", "filter", &[], "", None),
            vec![GALLERY_EFFECTS]
        );
        assert_eq!(
            isf_gallery_categories("Tunnel", "generator", &["raymarch".to_string()], "", None),
            vec![GALLERY_THREE_D]
        );
        // And the hybrid carries both baseline tags.
        let tags = module_tags_for_categories(
            "Ponder Orb",
            "isf",
            &[GALLERY_THREE_D, GALLERY_EFFECTS],
            &[],
        );
        assert!(tags.iter().any(|tag| tag == "scene"), "{tags:?}");
        assert!(tags.iter().any(|tag| tag == "effect"), "{tags:?}");
    }

    #[test]
    fn vec3_declaration_matching_is_token_aware() {
        assert!(!declares_vec3("const vec3 rosyorange = vec3(1.0);", "ro"));
        assert!(declares_vec3("vec3 ro=vec3(0.0);", "ro"));
        assert!(declares_vec3("vec3 ro = vec3(0.0);", "ro"));
        assert!(declares_vec3("vec3 dir;", "dir"));
    }

    #[test]
    fn normalise_drops_empty_entries_and_case_insensitive_duplicates() {
        assert_eq!(
            normalise_tags([" Mushroom ", "", "spore", "MUSHROOM", "biology"]),
            vec!["Mushroom", "spore", "biology"]
        );
    }

    #[test]
    fn every_native_module_name_has_a_descriptive_word() {
        let names = [
            "Ball",
            "Bands",
            "Bar",
            "Buffer",
            "Bullet Hell",
            "Bumpy Metaballs",
            "Caustic Observatory",
            "Counter",
            "Fisheye",
            "Grid Stretch",
            "Line",
            "Pixelate",
            "Plasma",
            "Polygon",
            "Smear",
            "Spore Grove",
            "Tesseract",
            "Text",
            "Texture 2D",
            "Video",
            "Waveform",
            "Webcam",
            "Wobble",
            "X Drips",
        ];
        for name in names {
            let tags = module_tags(name, "2d", None, &[]);
            assert!(
                tags.len() > 2,
                "{name} only has the baseline tags: {tags:?}"
            );
        }
    }
}
