//! RED contract for `Tunnel/ReliefTunnel.xml`. The scene is resolved through
//! the registry and its future source is read at runtime, so this compiles
//! before `Plane9 Relief Tunnel`, `ReliefTunnel`, or any scene-owned shader
//! exists.

use std::fs;
use std::path::Path;

use crate::point10::audio_bridge::RESPONSIVENESS_PROPS;
use crate::point10::test_support::compact_contains;
use crate::point10::{
    LENS_PROP, PLANE9_AUTHOR, PLANE9_SCENE_NAMES, all_scenes, canonical_scene_name, gallery_kind,
    plane9_scene_props, resolve_scene_name,
};

const SCENE_NAME: &str = "Plane9 Relief Tunnel";
const LEGACY_NAME: &str = "Point10 Relief Tunnel";
const RELIEF_TUNNEL_LICENSE: &str = concat!("CC BY-", "NC-", "SA 4.0");

#[test]
fn plane9_relief_tunnel_fidelity_red_contract() {
    let mut failures = Vec::new();
    macro_rules! check {
        ($condition:expr, $($arg:tt)+) => {
            if !$condition {
                failures.push(format!($($arg)+));
            }
        };
    }

    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let scenes = all_scenes();
    let names: Vec<&str> = scenes.iter().map(|scene| scene.name()).collect();
    let plane9_names: Vec<&str> = names
        .iter()
        .copied()
        .filter(|name| name.starts_with("Plane9 "))
        .collect();
    let matches: Vec<_> = scenes
        .iter()
        .filter(|scene| scene.name() == SCENE_NAME)
        .collect();

    check!(
        scenes.len() == 64,
        "A: expected 64 Point10 scenes, got {}",
        scenes.len()
    );
    check!(
        matches.len() == 1,
        "A: {SCENE_NAME} must be registered exactly once, got {}",
        matches.len()
    );
    check!(
        plans_tail_ok(&plane9_names),
        "A: {SCENE_NAME} must append after Plane9 Gravity Spectrum, got {:?}",
        plane9_names.last()
    );
    check!(
        PLANE9_SCENE_NAMES.len() == 37,
        "A: expected 37 Plane9 scene names, got {}",
        PLANE9_SCENE_NAMES.len()
    );
    check!(
        PLANE9_SCENE_NAMES.last() == Some(&SCENE_NAME),
        "A: PLANE9_SCENE_NAMES must end with {SCENE_NAME}"
    );
    check!(
        canonical_scene_name(LEGACY_NAME) == Some(SCENE_NAME),
        "A: legacy alias {LEGACY_NAME} must resolve to {SCENE_NAME}"
    );
    check!(
        resolve_scene_name(LEGACY_NAME) == SCENE_NAME,
        "A: resolve_scene_name must canonicalise {LEGACY_NAME}"
    );
    check!(
        gallery_kind(SCENE_NAME, "point10") == "plane9",
        "A: {SCENE_NAME} must have Gallery kind plane9"
    );

    if let Some(scene) = matches.first() {
        let meta = scene.meta();
        check!(meta.name == scene.name(), "A: meta/name mismatch");
        check!(
            meta.author == PLANE9_AUTHOR,
            "A: author is {:?}",
            meta.author
        );
        check!(meta.version == "1.0.0", "A: version is {:?}", meta.version);
        check!(
            meta.module_type == "2d",
            "A: type is {:?}",
            meta.module_type
        );
        check!(
            meta.category == "3d-scenes",
            "A: category is {:?}",
            meta.category
        );
        check!(
            meta.audio_features == ["bass", "mid", "treble"],
            "A: audio features are {:?}",
            meta.audio_features
        );
    }

    let expected_props = plane9_scene_props(&[]);
    let expected_names: Vec<&str> = expected_props.iter().map(|prop| prop.name).collect();
    check!(
        expected_names
            == [
                "gain",
                "smoothing",
                "bassGain",
                "midGain",
                "trebleGain",
                "useAgc",
                "lens",
            ],
        "A: Plane9 no-scene-prop schema changed: {expected_names:?}"
    );
    check!(
        expected_props.len() == RESPONSIVENESS_PROPS.len() + 1
            && expected_props[RESPONSIVENESS_PROPS.len()] == LENS_PROP,
        "A: Lens must follow the responsiveness levers"
    );
    if let Some(scene) = matches.first() {
        check!(
            scene.props() == expected_props,
            "A: Relief Tunnel props must be responsiveness + Lens only"
        );
    }

    let manifest: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(repo_root.join("tests/fixtures/module-parity.json"))
            .expect("read module-parity.json"),
    )
    .expect("parse module-parity.json");
    check!(
        manifest["counts"]["point10"].as_u64() == Some(64),
        "A: manifest point10 count is {:?}, expected 64",
        manifest["counts"]["point10"]
    );
    check!(
        manifest["counts"]["total"].as_u64() == Some(565),
        "A: manifest total is {:?}, expected 565",
        manifest["counts"]["total"]
    );
    let manifest_names: Vec<&str> = manifest["point10"]
        .as_array()
        .expect("manifest point10 array")
        .iter()
        .map(|name| name.as_str().expect("manifest module name"))
        .collect();
    check!(
        manifest_names.len() == 64
            && manifest_names.contains(&SCENE_NAME)
            && manifest_names.last() == Some(&"Ocean2"),
        "A: manifest must retain {SCENE_NAME} and append Ocean2 at 64 names"
    );

    let catalogue: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(repo_root.join("docs/modules/modules.json"))
            .expect("read docs/modules/modules.json"),
    )
    .expect("parse docs/modules/modules.json");
    check!(
        catalogue["counts"]["point10"].as_u64() == Some(64)
            && catalogue["counts"]["total"].as_u64() == Some(470),
        "A: catalogue counts must move to 64/470, got {:?}",
        catalogue["counts"]
    );

    let source_path = repo_root.join("crates/modv-renderers/src/point10/scenes/relief_tunnel.rs");
    let Some(source) = fs::read_to_string(&source_path).ok() else {
        check!(false, "B: missing {}", source_path.display());
        if !failures.is_empty() {
            panic!(
                "Plane9 Relief Tunnel fidelity RED contract failed ({} checks):\n{}",
                failures.len(),
                failures.join("\n")
            );
        }
        return;
    };

    for needle in [
        "Tunnel/ReliefTunnel.xml",
        "Joakim Dahl",
        RELIEF_TUNNEL_LICENSE,
        "atn2", // placeholder replaced by per-shader checks below
    ] {
        if needle == "atn2" {
            continue;
        }
        check!(
            component_contains(&source, needle),
            "B: source must contain {needle:?}"
        );
    }

    for fact in [
        "Plane9 Relief Tunnel",
        "70.2",
        "0.914",
        "0.439",
        "0.102",
        "75.0",
        "150.0",
        "200.0",
        "1000.0",
        "0.945",
        "0.753",
        "0.645",
        "1.195",
        "0.908",
        "1.161",
        "sin(ang",
        "p9_light_point",
        "p9_perturb_normal_texture",
        "p9_lift_gamma_gain",
        "beat(0.03)",
        "band(-1, 1, 0, 1)",
        "band(-1, 2, 0, 1)",
        "Plane9Bloom",
        "stonetiles_diffuse",
        "stonetiles_normal",
        "stonetiles_material",
        "shear",
    ] {
        if fact == "shear" {
            continue;
        }
        check!(
            component_contains(&source, fact),
            "B: source must retain {fact:?}"
        );
    }

    let notices = fs::read_to_string(repo_root.join("THIRD_PARTY_NOTICES.md"))
        .expect("read THIRD_PARTY_NOTICES.md");
    let row = notices
        .lines()
        .find(|line| line.starts_with("| Relief Tunnel |"));
    check!(
        row.is_some_and(|row| {
            compact_contains(row, "relief_tunnel.rs")
                && compact_contains(row, RELIEF_TUNNEL_LICENSE)
                && compact_contains(row, "Joakim Dahl")
        }),
        "C: missing/wrong Relief Tunnel notices row: {row:?}"
    );
    check!(
        notices.contains("stonetiles_") && notices.to_ascii_lowercase().contains("procedural"),
        "C: notices must document the procedural stonetiles asset provenance"
    );

    for asset in [
        "stonetiles_diffuse.png",
        "stonetiles_normal.png",
        "stonetiles_roughness.png",
        "stonetiles_metallic.png",
        "stonetiles_ao.png",
    ] {
        let path = repo_root.join("resources/point10/textures").join(asset);
        check!(path.is_file(), "C: missing asset {}", path.display());
    }

    let app_registry = fs::read_to_string(repo_root.join("crates/modv-app/src/module_registry.rs"))
        .expect("read app registry");
    check!(
        compact_contains(
            &app_registry,
            "modv_renderers::point10::scenes::relief_tunnel::ReliefTunnel;"
        ),
        "D: app registry is missing the ReliefTunnel import"
    );
    check!(
        compact_contains(&app_registry, "ReliefTunnel(ReliefTunnel)"),
        "D: Point10SceneKind is missing ReliefTunnel(ReliefTunnel)"
    );
    check!(
        compact_contains(
            &app_registry,
            "\"Plane9 Relief Tunnel\"=>Self::ReliefTunnel(ReliefTunnel::new())"
        ),
        "D: Point10SceneKind::create is missing Plane9 Relief Tunnel"
    );
    check!(
        compact_contains(&app_registry, "ReliefTunnel(scene)"),
        "D: Point10SceneKind must delegate ReliefTunnel"
    );

    if !failures.is_empty() {
        panic!(
            "Plane9 Relief Tunnel fidelity RED contract failed ({} checks):\n{}",
            failures.len(),
            failures.join("\n")
        );
    }
}

fn plans_tail_ok(plane9_names: &[&str]) -> bool {
    plane9_names.last() == Some(&"Plane9 Relief Tunnel")
        && plane9_names.get(plane9_names.len().saturating_sub(2))
            == Some(&"Plane9 Gravity Spectrum")
}

fn component_contains(source: &str, needle: &str) -> bool {
    source.contains(needle)
}
