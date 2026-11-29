use std::path::Path;

use modv_app::store_ops::Store;
use modv_ui::UiAction;
use modv_web::state::WebState;
use serde_json::{Map, Value, json};

struct ModuleCase {
    id: &'static str,
    module_name: &'static str,
    meta: Value,
    expected_blend: &'static str,
}

fn compatibility_cases() -> Vec<ModuleCase> {
    vec![
        ModuleCase {
            id: "key-missing",
            module_name: "Colour Key",
            meta: json!({ "name": "Colour Key", "enabled": true, "alpha": 0.75 }),
            expected_blend: "copy",
        },
        ModuleCase {
            id: "key-normal",
            module_name: "Colour Key",
            meta: json!({
                "name": "Colour Key",
                "enabled": true,
                "alpha": 0.75,
                "compositeOperation": "normal",
            }),
            expected_blend: "copy",
        },
        ModuleCase {
            id: "key-source-over",
            module_name: "Colour Key",
            meta: json!({
                "name": "Colour Key",
                "enabled": true,
                "compositeOperation": "source-over",
            }),
            expected_blend: "copy",
        },
        ModuleCase {
            id: "key-screen",
            module_name: "Colour Key",
            meta: json!({
                "name": "Colour Key",
                "enabled": true,
                "compositeOperation": "screen",
            }),
            expected_blend: "screen",
        },
        ModuleCase {
            id: "key-marked-normal",
            module_name: "Colour Key",
            meta: json!({
                "name": "Colour Key",
                "enabled": true,
                "compositeOperation": "normal",
                "defaultCompositeOperation": "copy",
            }),
            expected_blend: "normal",
        },
        ModuleCase {
            id: "key-marked-source-over",
            module_name: "Colour Key",
            meta: json!({
                "name": "Colour Key",
                "enabled": true,
                "compositeOperation": "source-over",
                "defaultCompositeOperation": "copy",
            }),
            expected_blend: "source-over",
        },
        ModuleCase {
            id: "key-marked-screen",
            module_name: "Colour Key",
            meta: json!({
                "name": "Colour Key",
                "enabled": true,
                "compositeOperation": "screen",
                "defaultCompositeOperation": "copy",
            }),
            expected_blend: "screen",
        },
        ModuleCase {
            id: "vhs-missing",
            module_name: "VHS Glitch",
            meta: json!({
                "name": "VHS Glitch",
                "enabled": true,
                "description": "VHS Glitch Style",
            }),
            expected_blend: "normal",
        },
        ModuleCase {
            id: "vhs-normal",
            module_name: "VHS Glitch",
            meta: json!({
                "name": "VHS Glitch",
                "enabled": false,
                "description": "VHS Glitch Style",
                "compositeOperation": "normal",
            }),
            expected_blend: "normal",
        },
        ModuleCase {
            id: "bloom-missing",
            module_name: "Bloom",
            meta: json!({ "name": "Bloom", "enabled": true }),
            expected_blend: "normal",
        },
        ModuleCase {
            id: "bands-source-over",
            module_name: "Bands",
            meta: json!({
                "name": "Bands",
                "enabled": true,
                "compositeOperation": "source-over",
            }),
            expected_blend: "source-over",
        },
    ]
}

fn raw_module(case: &ModuleCase) -> Value {
    json!({
        "$id": case.id,
        "$moduleName": case.module_name,
        "meta": case.meta,
        "props": {},
        "data": {},
        "$props": {},
    })
}

fn raw_modules(cases: &[ModuleCase]) -> Map<String, Value> {
    cases
        .iter()
        .map(|case| (case.id.to_string(), raw_module(case)))
        .collect()
}

fn module_ids(cases: &[ModuleCase]) -> Vec<&str> {
    cases.iter().map(|case| case.id).collect()
}

fn preset_document(cases: &[ModuleCase]) -> Value {
    json!({
        "groups": [{
            "id": "group-legacy",
            "name": "Effects",
            "hidden": false,
            "modules": module_ids(cases),
            "enabled": 1,
            "alpha": 1,
            "inherit": true,
            "inheritFrom": -1,
            "pipeline": false,
            "clearing": true,
            "compositeOperation": "normal",
        }],
        "modules": raw_modules(cases),
        "inputs": { "focusedInput": null, "inputs": {}, "inputLinks": {} },
        "expressions": { "assignments": {} },
        "tweens": [],
        "midi": {},
    })
}

fn scene_document(cases: &[ModuleCase]) -> Value {
    let mut scene = preset_document(cases);
    scene["id"] = json!("scene-legacy-colour-key");
    scene["name"] = json!("Legacy Colour Key");
    scene["enabled"] = json!(true);
    scene["minSeconds"] = json!(4.0);
    scene["maxSeconds"] = json!(8.0);
    scene
}

fn check(failures: &mut Vec<String>, condition: bool, message: impl Into<String>) {
    if !condition {
        failures.push(message.into());
    }
}

fn check_saved_fields(
    failures: &mut Vec<String>,
    context: &str,
    case: &ModuleCase,
    actual: &Value,
) {
    let Some(original) = case.meta.as_object() else {
        check(
            failures,
            false,
            format!("{context}: fixture meta is not an object"),
        );
        return;
    };
    for (key, value) in original {
        if matches!(
            key.as_str(),
            "compositeOperation" | "defaultCompositeOperation"
        ) {
            continue;
        }
        check(
            failures,
            actual.get(key) == Some(value),
            format!(
                "{context}: saved meta field {key:?} changed: expected {value:?}, got {:?}",
                actual.get(key)
            ),
        );
    }
}

fn check_case_meta(
    failures: &mut Vec<String>,
    context: &str,
    case: &ModuleCase,
    actual: &Value,
    exact_control_meta: bool,
) {
    if case.module_name != "Colour Key" {
        if exact_control_meta {
            check(
                failures,
                actual == &case.meta,
                format!(
                    "{context}: non-Colour-Key metadata must remain untouched: expected {:?}, got {actual:?}",
                    case.meta
                ),
            );
            return;
        }
        check(
            failures,
            actual.get("compositeOperation").and_then(Value::as_str) == Some(case.expected_blend),
            format!(
                "{context}: expected {} blend {:?}, got {:?}",
                case.module_name,
                case.expected_blend,
                actual.get("compositeOperation")
            ),
        );
        check(
            failures,
            actual.get("defaultCompositeOperation").is_none(),
            format!(
                "{context}: {} must not gain a Colour Key default marker, got {:?}",
                case.module_name,
                actual.get("defaultCompositeOperation")
            ),
        );
        check_saved_fields(failures, context, case, actual);
        return;
    }

    check(
        failures,
        actual.get("compositeOperation").and_then(Value::as_str) == Some(case.expected_blend),
        format!(
            "{context}: expected Colour Key blend {:?}, got {:?}",
            case.expected_blend,
            actual.get("compositeOperation")
        ),
    );
    check(
        failures,
        actual
            .get("defaultCompositeOperation")
            .and_then(Value::as_str)
            == Some("copy"),
        format!(
            "{context}: expected defaultCompositeOperation \"copy\", got {:?}",
            actual.get("defaultCompositeOperation")
        ),
    );
    check_saved_fields(failures, context, case, actual);
}

#[test]
fn legacy_colour_key_blends_migrate_without_changing_other_modules() {
    let cases = compatibility_cases();
    let mut failures = Vec::new();
    let corpus = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../resources/isf");
    assert!(
        corpus.is_dir(),
        "ISF corpus missing at {}",
        corpus.display()
    );

    // Native Store::restore: legacy normal aliases become copy, explicit
    // non-normal blends survive, and the marker protects deliberate new choices.
    let mut restored = Store::with_state_path_and_isf(None, Some(&corpus));
    restored
        .restore(&preset_document(&cases))
        .expect("raw legacy preset restores");
    for case in &cases {
        let Some(module) = restored.state().modules.get(case.id) else {
            failures.push(format!("Store::restore: module {} disappeared", case.id));
            continue;
        };
        check_case_meta(
            &mut failures,
            &format!("Store::restore {}", case.id),
            case,
            &module.meta,
            true,
        );
    }

    // Native Scene import and apply: the stored document is migrated and the
    // materialised live modules use the same compatibility policy.
    let mut scene_store = Store::with_state_path_and_isf(None, Some(&corpus));
    let imported = scene_store
        .dispatch(
            "scenes/loadSceneFromJson",
            json!({
                "scene": scene_document(&cases),
                "apply": false,
                "persist": false,
            }),
        )
        .expect("legacy Scene imports");
    for case in &cases {
        check_case_meta(
            &mut failures,
            &format!("Scene import {}", case.id),
            case,
            &imported["modules"][case.id]["meta"],
            true,
        );
    }
    scene_store
        .dispatch(
            "scenes/applyScene",
            json!({ "sceneId": "scene-legacy-colour-key" }),
        )
        .expect("legacy Scene applies");
    let group = scene_store
        .state()
        .groups
        .iter()
        .find(|group| group.name == "Effects" && group.transition_ghost != Some(true))
        .expect("applied Effects group");
    check(
        &mut failures,
        group.modules.len() == cases.len(),
        format!(
            "Scene apply: expected {} live modules, got {}",
            cases.len(),
            group.modules.len()
        ),
    );
    for (case, live_id) in cases.iter().zip(&group.modules) {
        let Some(module) = scene_store.state().modules.get(live_id) else {
            failures.push(format!("Scene apply: live module {} disappeared", case.id));
            continue;
        };
        check_case_meta(
            &mut failures,
            &format!("Scene apply {}", case.id),
            case,
            &module.meta,
            false,
        );
    }

    // Browser module creation uses the registry default rather than forcing
    // every ISF module to normal.
    let mut browser = WebState::new();
    for (module_name, expected_blend, expects_marker) in [
        ("Colour Key", "copy", true),
        ("VHS Glitch", "normal", false),
        ("Bloom", "normal", false),
    ] {
        let id = browser
            .add_module(module_name)
            .unwrap_or_else(|| panic!("bundled registry knows {module_name}"));
        let module = &browser.state().modules[&id];
        check(
            &mut failures,
            module
                .meta
                .get("compositeOperation")
                .and_then(Value::as_str)
                == Some(expected_blend),
            format!(
                "WebState::add_module {module_name}: expected blend {expected_blend:?}, got {:?}",
                module.meta.get("compositeOperation")
            ),
        );
        let marker = module
            .meta
            .get("defaultCompositeOperation")
            .and_then(Value::as_str);
        check(
            &mut failures,
            marker == if expects_marker { Some("copy") } else { None },
            format!("WebState::add_module {module_name}: unexpected default marker {marker:?}"),
        );
    }

    // Browser localStorage restore applies the same one-time migration to raw
    // engine-state.json modules while leaving every control module byte-for-byte
    // equivalent in metadata.
    let mut document = WebState::new().to_persisted_json();
    document["engine"]["modules"] = Value::Object(raw_modules(&cases));
    document["engine"]["groups"][0]["modules"] = json!(module_ids(&cases));
    document["groupId"] = json!("web-group-1");
    document["nextId"] = json!(100);
    let mut restored_browser = WebState::new();
    check(
        &mut failures,
        restored_browser.restore_persisted_json(&document),
        "WebState::restore_persisted_json rejected the legacy document",
    );
    for case in &cases {
        let Some(module) = restored_browser.state().modules.get(case.id) else {
            failures.push(format!(
                "WebState::restore_persisted_json: module {} disappeared",
                case.id
            ));
            continue;
        };
        check_case_meta(
            &mut failures,
            &format!("WebState::restore_persisted_json {}", case.id),
            case,
            &module.meta,
            true,
        );
    }

    // Browser Scene apply materialises raw module documents directly rather
    // than going through add_module or engine-state restore, so it needs the
    // same one-time migration at that boundary.
    document["scenes"]["scenes"] = json!([scene_document(&cases)]);
    let mut scene_browser = WebState::new();
    check(
        &mut failures,
        scene_browser.restore_persisted_json(&document),
        "WebState::restore_persisted_json rejected the legacy Scene document",
    );
    check(
        &mut failures,
        scene_browser.apply_action(&UiAction::new(
            "scenes/applyScene",
            json!({ "sceneId": "scene-legacy-colour-key" }),
        )),
        "WebState could not apply the legacy Scene",
    );
    if let Some(group) = scene_browser
        .state()
        .groups
        .iter()
        .find(|group| group.name == "Effects" && group.transition_ghost != Some(true))
    {
        check(
            &mut failures,
            group.modules.len() == cases.len(),
            format!(
                "WebState Scene apply: expected {} live modules, got {}",
                cases.len(),
                group.modules.len()
            ),
        );
        for (case, live_id) in cases.iter().zip(&group.modules) {
            let Some(module) = scene_browser.state().modules.get(live_id) else {
                failures.push(format!(
                    "WebState Scene apply: live module {} disappeared",
                    case.id
                ));
                continue;
            };
            check_case_meta(
                &mut failures,
                &format!("WebState Scene apply {}", case.id),
                case,
                &module.meta,
                true,
            );
        }
    } else {
        failures.push("WebState Scene apply: Effects group disappeared".to_string());
    }

    assert!(
        failures.is_empty(),
        "legacy Colour Key compatibility failures:\n{}",
        failures.join("\n")
    );
}
