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
        "Point10 Water Ripple" => &["water", "ripple", "fluid"],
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

/// Merge the renderer baseline, header tags, name words and curated extras.
pub fn module_tags(
    name: &str,
    kind: &str,
    category: Option<&str>,
    header_tags: &[String],
) -> Vec<String> {
    let mut tags: Vec<String> = Vec::new();

    let baseline = match category {
        Some("effects") => "effect",
        Some("2d-scenes" | "3d-scenes") => "scene",
        _ => match kind {
            "2d" | "point10" | "milkdrop" => "scene",
            _ => "effect",
        },
    };
    tags.push(baseline.to_string());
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
    fn spore_grove_gets_biological_tags() {
        let tags = module_tags("Spore Grove", "point10", Some("3d-scenes"), &[]);
        for expected in [
            "mushroom", "spore", "biology", "organic", "scene", "point10",
        ] {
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
