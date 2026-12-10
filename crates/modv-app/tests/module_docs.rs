//! Guards for the generated GitHub Pages module catalogue.
//!
//! The catalogue is produced from the same `ModuleRegistry` the app uses, so
//! it must cover every registered module, carry real metadata/props, and ship
//! compilable WGSL for every shader/ISF module that gets a live browser
//! preview. These tests run without a GPU: translation is CPU-only.

use std::path::Path;

use modv_app::module_docs::{build_document, split_documents, write_documents};
use modv_app::module_registry::ModuleRegistry;

fn corpus() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../resources/isf")
        .leak()
}

/// The catalogue document, built once and shared by every test in this
/// binary. `build_document` walks the whole registry and translates every
/// ISF preview, so rebuilding it per test dominated this suite's runtime;
/// the document is a read-only value, so sharing changes no assertion.
/// `document_is_deterministic` is the exception: it builds fresh documents
/// precisely to prove two builds agree.
fn document() -> &'static serde_json::Value {
    static DOCUMENT: std::sync::OnceLock<serde_json::Value> = std::sync::OnceLock::new();
    DOCUMENT.get_or_init(|| build_document(corpus()))
}

fn manifest() -> serde_json::Value {
    serde_json::from_str(include_str!("../../../tests/fixtures/module-parity.json"))
        .expect("the parity manifest must be valid JSON")
}

#[test]
fn document_covers_every_registered_module_in_the_parity_manifest() {
    let doc = document();
    let manifest = manifest();
    let modules = doc["modules"].as_array().expect("modules array");

    assert_eq!(doc["schema"].as_u64(), Some(1));
    assert_eq!(
        doc["counts"]["total"].as_u64(),
        manifest["counts"]["total"].as_u64(),
        "the catalogue must publish its own total"
    );
    assert_eq!(
        modules.len(),
        manifest["counts"]["total"].as_u64().unwrap() as usize
    );

    for (key, kind) in [
        ("twoD", "2d"),
        ("point10", "point10"),
        ("shader", "shader"),
        ("isf", "isf"),
    ] {
        let expected = manifest["counts"][key].as_u64().unwrap() as usize;
        let actual = modules.iter().filter(|m| m["kind"] == kind).count();
        assert_eq!(actual, expected, "wrong {kind} count in the catalogue");
    }
}

#[test]
fn every_registered_module_has_a_descriptive_tag_beyond_its_baseline() {
    let registry = ModuleRegistry::build(Some(corpus()));
    let registered = registry.registered_modules();
    let modules = registered.as_object().expect("registered modules object");

    let mut offenders = Vec::new();
    for name in modules.keys() {
        let tags = registry
            .descriptive_tags(name)
            .unwrap_or_else(|| panic!("{name} has no tags"));
        let kind = registry.kind(name).expect("kind");
        let descriptive = tags
            .iter()
            .filter(|tag| {
                !matches!(tag.as_str(), "scene" | "effect")
                    && tag.as_str() != kind.as_str()
                    && tag.as_str() != "plane9"
            })
            .count();
        if descriptive == 0 {
            offenders.push(format!("{name}: {tags:?}"));
        }
    }
    assert!(
        offenders.is_empty(),
        "modules without a descriptive tag:\n{}",
        offenders.join("\n")
    );
}

#[test]
fn every_module_has_a_unique_id_and_a_real_name() {
    let doc = document();
    let modules = doc["modules"].as_array().unwrap();

    let mut ids = std::collections::HashSet::new();
    for module in modules {
        let id = module["id"].as_str().expect("module id");
        let name = module["name"].as_str().expect("module name");
        assert!(
            !id.is_empty() && !name.is_empty(),
            "empty id/name: {module}"
        );
        assert!(ids.insert(id.to_string()), "duplicate module id: {id}");
        assert!(
            id.chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'),
            "id must be URL-safe: {id}"
        );
    }
}

#[test]
fn shader_and_isf_modules_ship_compilable_wgsl_previews() {
    let doc = document();
    let modules = doc["modules"].as_array().unwrap();

    let mut shader_previews = 0;
    let mut isf_previews = 0;
    for module in modules {
        match module["kind"].as_str().unwrap() {
            "shader" => {
                shader_previews += 1;
                let preview = &module["preview"];
                assert_eq!(
                    preview["kind"], "shader",
                    "{} has no shader preview",
                    module["name"]
                );
                let wgsl = preview["wgsl"].as_str().expect("shader WGSL");
                assert!(
                    wgsl.contains("@fragment"),
                    "shader WGSL missing fragment stage"
                );
                assert!(preview["sharedUniformBytes"].as_u64() == Some(160));
            }
            "isf" => {
                isf_previews += 1;
                let preview = &module["preview"];
                assert_eq!(
                    preview["kind"], "isf",
                    "{} has no ISF preview",
                    module["name"]
                );
                let wgsl = preview["wgsl"].as_str().expect("ISF WGSL");
                assert!(
                    wgsl.contains("fn main"),
                    "ISF WGSL missing fragment entry point"
                );
                let layout = &preview["uniformLayout"];
                let size = layout["size"].as_u64().expect("uniform size");
                assert!(
                    size >= 16 && size % 16 == 0,
                    "bad uniform size for {}",
                    module["name"]
                );
            }
            "2d" | "point10" => {
                assert!(
                    module["preview"].is_null(),
                    "2D/Point10 previews are engine-only"
                );
            }
            other => panic!("unexpected module kind: {other}"),
        }
    }
    assert_eq!(shader_previews, 35);
    assert_eq!(isf_previews, 450);
}

#[test]
fn props_and_metadata_are_included_for_gallery_cards() {
    let doc = document();
    let modules = doc["modules"].as_array().unwrap();

    let plasma = modules
        .iter()
        .find(|m| m["name"] == "Plasma")
        .expect("Plasma is a built-in shader");
    assert_eq!(plasma["kind"], "shader");
    assert!(plasma["props"].as_array().unwrap().len() >= 3);
    assert!(plasma["props"][0]["default"].is_number());

    let bloom = modules
        .iter()
        .find(|m| m["name"] == "Bloom" && m["kind"] == "isf")
        .expect("Bloom is in the ISF corpus");
    assert_eq!(bloom["source"], "resources/isf/Bloom.fs");
    assert_eq!(bloom["passes"].as_u64(), Some(7));
    assert!(
        bloom["props"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["name"] == "inputImage")
    );
}

#[test]
fn manga_screentone_is_registered_with_its_comic_controls() {
    let doc = document();
    let module = doc["modules"]
        .as_array()
        .expect("modules array")
        .iter()
        .find(|module| module["name"] == "Manga Screentone" && module["kind"] == "isf")
        .expect("Manga Screentone is bundled in the ISF corpus");

    assert_eq!(module["source"], "resources/isf/Manga Screentone.fs");
    assert!(
        module["author"]
            .as_str()
            .is_some_and(|author| author.contains("GameShipKit")),
        "Manga Screentone must retain the upstream author credit"
    );
    let props = module["props"].as_array().expect("Manga Screentone props");
    for name in [
        "inputImage",
        "keep_color",
        "paper_color",
        "ink_color",
        "tone_steps",
        "pattern",
        "pattern_size",
        "pattern_angle",
        "pattern_reach",
        "pattern_strength",
        "outline_strength",
        "outline_threshold",
        "outline_width",
    ] {
        assert!(
            props.iter().any(|prop| prop["name"] == name),
            "Manga Screentone is missing control {name}"
        );
    }
    assert!(
        module["preview"]["wgsl"]
            .as_str()
            .is_some_and(|wgsl| wgsl.contains("fn main")),
        "Manga Screentone must ship a compilable preview"
    );
}

#[test]
fn comic_sobel_outline_is_registered_with_its_controls() {
    let doc = document();
    let module = doc["modules"]
        .as_array()
        .expect("modules array")
        .iter()
        .find(|module| module["name"] == "Comic Sobel Outline" && module["kind"] == "isf")
        .expect("Comic Sobel Outline is bundled in the ISF corpus");

    assert_eq!(module["source"], "resources/isf/Comic Sobel Outline.fs");
    assert!(
        module["author"]
            .as_str()
            .is_some_and(|author| author.contains("Adam Frisby")),
        "Comic Sobel Outline must retain the upstream author credit"
    );
    let props = module["props"]
        .as_array()
        .expect("Comic Sobel Outline props");
    for name in [
        "inputImage",
        "outline_width",
        "edge_threshold",
        "edge_softness",
        "sobel_scale",
        "outline_color",
        "outline_darkness",
        "edge_mode",
        "output_mode",
    ] {
        assert!(
            props.iter().any(|prop| prop["name"] == name),
            "Comic Sobel Outline is missing control {name}"
        );
    }
    assert!(
        module["preview"]["wgsl"]
            .as_str()
            .is_some_and(|wgsl| wgsl.contains("fn main")),
        "Comic Sobel Outline must ship a compilable preview"
    );
}

#[test]
fn danner_starkly_is_registered_with_its_rotoscope_controls() {
    let doc = document();
    let module = doc["modules"]
        .as_array()
        .expect("modules array")
        .iter()
        .find(|module| module["name"] == "danner_starkly" && module["kind"] == "isf")
        .expect("danner_starkly is bundled in the ISF corpus");

    assert_eq!(module["source"], "resources/isf/danner_starkly.fs");
    assert!(
        module["author"]
            .as_str()
            .is_some_and(|author| author.contains("VmodV contributors")),
        "danner_starkly must retain its MIT copyright credit"
    );
    let props = module["props"].as_array().expect("danner_starkly props");
    for name in [
        "inputImage",
        "smoothing",
        "colorSteps",
        "bandSoftness",
        "saturation",
        "edgeThreshold",
        "edgeThickness",
        "edgeOpacity",
        "inkColor",
    ] {
        assert!(
            props.iter().any(|prop| prop["name"] == name),
            "danner_starkly is missing control {name}"
        );
    }
    assert!(
        module["preview"]["wgsl"]
            .as_str()
            .is_some_and(|wgsl| wgsl.contains("fn main")),
        "danner_starkly must ship a compilable preview"
    );
}

#[test]
fn written_pages_files_split_metadata_from_wgsl() {
    let dir = std::env::temp_dir().join(format!("modv-module-docs-{}", std::process::id()));
    write_documents(corpus(), &dir).expect("write the Pages data files");

    let catalog_text = std::fs::read_to_string(dir.join("modules.json")).unwrap();
    assert!(
        catalog_text.len() < 2_000_000,
        "the catalogue should stay small enough to load on the front page"
    );
    let catalog: serde_json::Value = serde_json::from_str(&catalog_text).unwrap();
    let previews_text = std::fs::read_to_string(dir.join("previews.json")).unwrap();
    let previews: serde_json::Value = serde_json::from_str(&previews_text).unwrap();

    for module in catalog["modules"].as_array().unwrap() {
        if module["preview"].is_null() {
            continue;
        }
        let id = module["id"].as_str().unwrap();
        assert_eq!(module["preview"]["wgsl"], serde_json::Value::Null);
        assert!(
            previews[id]["wgsl"].as_str().is_some(),
            "missing WGSL for {id}"
        );
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn document_is_deterministic() {
    let first = build_document(corpus());
    let second = build_document(corpus());
    assert_eq!(
        first, second,
        "the catalogue must be byte-stable across runs"
    );
}

/// Transition shaders are Scene-level effects: they stay registered for the
/// transition picker, but the static catalogue should only publish modules
/// that can be browsed and previewed on their own.
#[test]
fn published_catalogue_excludes_transition_modules() {
    let full = document();
    assert_eq!(
        full["modules"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|module| module["category"] == "transition")
            .count(),
        95,
        "every transition remains in the registry document"
    );

    let (metadata, previews) = split_documents(full);
    let modules = metadata["modules"].as_array().unwrap();
    assert!(
        modules
            .iter()
            .all(|module| module["category"] != "transition"),
        "the published catalogue must not list transition modules"
    );
    assert_eq!(metadata["counts"]["total"], 467);
    assert_eq!(metadata["counts"]["2d"], 16);
    assert_eq!(metadata["counts"]["point10"], 61);
    assert_eq!(metadata["counts"]["shader"], 35);
    assert_eq!(metadata["counts"]["isf"], 355);
    assert_eq!(previews.as_object().unwrap().len(), 390);

    for id in ["fade", "crosszoom", "plane9-crossfade", "rotate-scale-fade"] {
        assert!(
            !modules.iter().any(|module| module["id"] == id),
            "{id} must not be published"
        );
        assert!(
            previews.get(id).is_none(),
            "{id} preview must not be published"
        );
    }
}
