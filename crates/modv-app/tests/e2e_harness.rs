//! Process-level e2e tests for the VmodV shell's control socket.
//!
//! Run with:
//!
//! ```text
//! make engine-test ARGS="-p modv-app --test e2e_harness -- --test-threads=1"
//! ```
//!
//! Each test launches the real `modv` binary (the one Cargo just built) under
//! Xvfb when the environment has no display. See `tests/e2e/mod.rs` for the
//! harness and `docs/vmodv-e2e.md` for the protocol/mapping notes.

#![cfg(unix)] // the control harness uses Unix-domain sockets

use std::path::Path;
use std::time::{Duration, Instant};

mod e2e;

use serde_json::{Map, Value, json};

use e2e::VmodvHarness;

fn transition_scene(id: &str, name: &str, colour: Value) -> Value {
    let group_id = format!("{id}-group");
    let module_id = format!("{id}-bar");
    let mut modules = Map::new();
    modules.insert(
        module_id.clone(),
        json!({
            "$id": module_id.clone(),
            "$moduleName": "Bar",
            "meta": { "name": "Bar", "enabled": true },
            "props": {
                "thickness": 180.0,
                "strobe": 0,
                "rotation": 0.0,
                "color1": colour.clone(),
                "color2": colour,
            },
            "data": {},
            "$props": {},
        }),
    );
    json!({
        "id": id,
        "name": name,
        "enabled": true,
        "layers": [{
            "groups": [{
                "id": group_id,
                "name": "Background",
                "hidden": false,
                "modules": [module_id],
                "enabled": 1,
                "alpha": 1,
                "inherit": false,
                "inheritFrom": -1,
                "pipeline": false,
                "clearing": true,
                "compositeOperation": "normal",
            }]
        }],
        "modules": Value::Object(modules),
    })
}

fn load_rgba(path: &Path) -> image::RgbaImage {
    image::open(path)
        .unwrap_or_else(|error| panic!("decode screenshot {}: {error}", path.display()))
        .to_rgba8()
}

fn centre_rgb(image: &image::RgbaImage) -> [u8; 3] {
    let (width, height) = image.dimensions();
    assert!(width > 0 && height > 0, "screenshot is non-empty");
    let [r, g, b, _] = image.get_pixel(width / 2, height / 2).0;
    [r, g, b]
}

fn mean_rgb_diff(a: &image::RgbaImage, b: &image::RgbaImage) -> f64 {
    assert_eq!(
        a.dimensions(),
        b.dimensions(),
        "screenshots have matching dimensions"
    );
    let (width, height) = a.dimensions();
    let mut sum = 0.0_f64;
    for (left, right) in a.pixels().zip(b.pixels()) {
        let [lr, lg, lb, _] = left.0;
        let [rr, rg, rb, _] = right.0;
        sum += (lr as f64 - rr as f64).abs();
        sum += (lg as f64 - rg as f64).abs();
        sum += (lb as f64 - rb as f64).abs();
    }
    sum / (width as f64 * height as f64 * 3.0)
}

fn scene_with_groups(state: &Value) -> Value {
    state["scenes"]
        .as_array()
        .expect("scenes array")
        .iter()
        .find(|scene| {
            scene
                .get("layers")
                .and_then(Value::as_array)
                .is_some_and(|layers| {
                    layers.iter().any(|layer| {
                        layer
                            .get("groups")
                            .and_then(Value::as_array)
                            .is_some_and(|groups| !groups.is_empty())
                    })
                })
        })
        .cloned()
        .unwrap_or_else(|| panic!("no default Scene with Groups in {state}"))
}

#[test]
fn vmodv_shell_serves_state_seeds_defaults_and_quits_cleanly() {
    let mut app = VmodvHarness::builder().width(640).height(360).spawn();

    let pong = app.wait_ready();
    assert_eq!(pong["pong"], json!(true), "{pong}");
    assert_eq!(pong["pid"], json!(app.pid()));

    let version = app.version();
    assert_eq!(version["binary"], json!("modv"), "{version}");
    assert_eq!(version["protocol"], json!(1), "{version}");
    assert!(version["version"].is_string(), "{version}");

    let state = app.state();
    let groups = state["groups"].as_array().expect("groups array");
    assert_eq!(
        groups.len(),
        1,
        "a fresh userData starts with Electron's default Group: {state}"
    );
    assert_eq!(groups[0]["name"], json!("New Group"), "{state}");
    assert_eq!(groups[0]["enabled"], json!(1), "{state}");
    let scenes = state["scenes"].as_array().expect("scenes array");
    assert!(
        !scenes.is_empty(),
        "default Scenes are seeded before readiness: {state}"
    );
    assert!(
        scenes.iter().all(|scene| scene.get("id").is_some()),
        "every seeded Scene has an id: {state}"
    );
    assert_eq!(state["defaultsSeeded"], json!(true), "{state}");
    assert!(state["audio"].is_object(), "audio summary: {state}");
    assert!(state["tweens"].is_array(), "tweens are part of state");
    assert!(state["inputs"].is_object(), "inputs are part of state");
    assert!(state["performance"].is_object(), "{state}");
    assert!(
        state["_engine"]["framesPresented"].is_u64(),
        "the engine sidecar mirrors engine-state.json: {state}"
    );
    assert_eq!(state["runtime"]["window"], json!([640, 360]));
    assert_eq!(
        state["runtime"]["socket"],
        json!(app.socket_path().to_string_lossy())
    );

    let quit = app.quit();
    assert_eq!(quit["quitting"], json!(true), "{quit}");
    app.assert_exit(0);
    assert!(
        !app.socket_path().exists(),
        "a graceful quit unlinks the control socket"
    );

    let snapshot_path = app.state_path().to_path_buf();
    let snapshot = std::fs::read_to_string(&snapshot_path).unwrap_or_else(|error| {
        panic!(
            "quit must write {}: {error}\n--- logs ---\n{}",
            snapshot_path.display(),
            app.logs()
        )
    });
    let snapshot: Value = serde_json::from_str(&snapshot).expect("engine-state.json is JSON");
    assert!(snapshot["groups"].is_array(), "{snapshot}");
    assert!(snapshot["modules"].is_object(), "{snapshot}");
    assert!(snapshot["_engine"].is_object(), "{snapshot}");
}

#[test]
fn dispatch_updates_state_and_screenshot_writes_a_png() {
    let mut app = VmodvHarness::builder().width(640).height(360).spawn();
    app.wait_ready();

    let group = app.dispatch("groups/createGroup", json!({ "name": "E2E" }));
    assert_eq!(group["name"], json!("E2E"), "{group}");
    let state = app.state();
    assert!(
        state["groups"]
            .as_array()
            .expect("groups array")
            .iter()
            .any(|candidate| candidate["name"] == json!("E2E")),
        "groups/createGroup is reflected in state: {state}"
    );

    let scene = scene_with_groups(&state);
    let scene_id = scene["id"].as_str().expect("Scene id").to_string();
    app.dispatch("scenes/applyScene", json!({ "sceneId": scene_id }));
    let state = app.state();
    assert_eq!(state["appliedSceneId"], json!(scene_id), "{state}");
    assert!(
        !state["groups"].as_array().expect("groups array").is_empty(),
        "applying a Scene builds its live Groups: {state}"
    );
    assert!(
        state["runtime"]["frames"].as_u64().unwrap_or(0) > 0,
        "the render loop advanced: {state}"
    );

    let png_path = app.temp_dir().join("frame.png");
    let screenshot = app.screenshot(&png_path, Some(320), Some(180));
    assert_eq!(screenshot["width"], json!(320), "{screenshot}");
    assert_eq!(screenshot["height"], json!(180), "{screenshot}");
    assert_eq!(screenshot["path"], json!(png_path.to_string_lossy()));

    let bytes = std::fs::read(&png_path).unwrap_or_else(|error| {
        panic!(
            "screenshot must write {}: {error}\n--- logs ---\n{}",
            png_path.display(),
            app.logs()
        )
    });
    assert!(bytes.len() > 100, "PNG has content ({} bytes)", bytes.len());
    assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n", "PNG signature");
    assert_eq!(
        screenshot["bytes"].as_u64(),
        Some(bytes.len() as u64),
        "{screenshot}"
    );
    let image = image::open(&png_path)
        .expect("decode screenshot")
        .to_rgba8();
    assert_eq!(image.dimensions(), (320, 180));

    app.quit();
    app.assert_exit(0);
}

#[test]
fn control_socket_reports_errors_reconnects_and_logs() {
    let mut app = VmodvHarness::spawn();
    app.wait_ready();

    let error = app
        .call(json!({ "cmd": "not-a-command" }))
        .expect_err("unknown commands fail");
    assert!(error.contains("unknown cmd"), "{error}");

    let error = app
        .try_dispatch("modules/updateProp", json!({}))
        .expect_err("missing fields fail");
    assert!(error.contains("moduleId"), "{error}");

    // A dropped connection must not take the server down.
    app.disconnect();
    let pong = app.ping();
    assert_eq!(pong["pong"], json!(true), "{pong}");

    let logs = app.logs();
    assert!(
        logs.contains("control socket listening"),
        "the shell announces the socket:\n{logs}"
    );

    app.quit();
    app.assert_exit(0);
}

#[test]
fn entering_a_standalone_scene_crossfades_in_the_real_binary() {
    let mut app = VmodvHarness::builder().width(640).height(360).spawn();
    app.wait_ready();

    let state = app.state();
    let with_groups: Vec<Value> = state["scenes"]
        .as_array()
        .expect("scenes array")
        .iter()
        .filter(|scene| {
            scene
                .get("layers")
                .and_then(Value::as_array)
                .is_some_and(|layers| {
                    layers.iter().any(|layer| {
                        layer
                            .get("groups")
                            .and_then(Value::as_array)
                            .is_some_and(|groups| !groups.is_empty())
                    })
                })
        })
        .cloned()
        .collect();
    assert!(
        with_groups.len() >= 2,
        "the seeded Scene set has at least two Scenes with Groups"
    );
    let source_id = with_groups[0]["id"]
        .as_str()
        .expect("source Scene id")
        .to_string();
    let target_id = with_groups[1]["id"]
        .as_str()
        .expect("target Scene id")
        .to_string();
    assert_ne!(source_id, target_id);

    app.dispatch(
        "scenes/setSceneStandalone",
        json!({ "sceneId": target_id, "standalone": true }),
    );
    app.dispatch(
        "scenes/updatePerformance",
        json!({ "config": { "allowedTransitions": ["None"], "transitionSeconds": 2 } }),
    );
    app.dispatch("scenes/applyScene", json!({ "sceneId": source_id }));
    app.dispatch("scenes/applyScene", json!({ "sceneId": target_id }));

    let is_ghost =
        |group: &Value| group.get("transitionGhost").and_then(Value::as_bool) == Some(true);

    let state = app.state();
    let groups = state["groups"].as_array().expect("groups array");
    assert!(
        groups.iter().any(|group| {
            is_ghost(group)
                && group.get("sceneId").and_then(Value::as_str) == Some(source_id.as_str())
        }),
        "entering a standalone Scene keeps the outgoing Groups alive as transitionGhost: {state}"
    );
    let incoming: Vec<&Value> = groups
        .iter()
        .filter(|group| {
            !is_ghost(group)
                && group.get("sceneId").and_then(Value::as_str) == Some(target_id.as_str())
        })
        .collect();
    assert!(
        !incoming.is_empty(),
        "the incoming target Scene Groups are live: {state}"
    );
    assert!(
        incoming
            .iter()
            .any(|group| { group.get("alpha").and_then(Value::as_f64).unwrap_or(1.0) < 1.0 }),
        "at least one incoming target Group is still fading in: {state}"
    );

    let mut cleared = false;
    let mut last_state = Value::Null;
    for _ in 0..80 {
        last_state = app.state();
        let groups = last_state["groups"].as_array().expect("groups array");
        if !groups.iter().any(is_ghost) {
            cleared = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert!(
        cleared,
        "the standalone crossfade completes within 8 s: {last_state}"
    );

    let groups = last_state["groups"].as_array().expect("groups array");
    let live_scene_groups: Vec<&Value> = groups
        .iter()
        .filter(|group| !is_ghost(group) && group.get("sceneId").and_then(Value::as_str).is_some())
        .collect();
    assert!(
        !live_scene_groups.is_empty(),
        "the target Scene stays live: {last_state}"
    );
    assert!(
        live_scene_groups.iter().all(|group| {
            group.get("sceneId").and_then(Value::as_str) == Some(target_id.as_str())
        }),
        "only target Scene Groups remain live after the crossfade: {last_state}"
    );
    assert!(
        !groups.iter().any(|group| {
            !is_ghost(group)
                && group.get("sceneId").and_then(Value::as_str) == Some(source_id.as_str())
        }),
        "no source Scene Groups remain live after the crossfade: {last_state}"
    );

    let quit = app.quit();
    assert_eq!(quit["quitting"], json!(true), "{quit}");
    app.assert_exit(0);
}

#[test]
fn standalone_crossfade_blends_mid_fade_and_settles_in_the_real_binary() {
    let mut app = VmodvHarness::builder().width(320).height(180).spawn();
    app.wait_ready();

    let red = json!({ "r": 1.0, "g": 0.0, "b": 0.0, "a": 1.0 });
    let blue = json!({ "r": 0.0, "g": 0.0, "b": 1.0, "a": 1.0 });
    let documents = [
        (
            transition_scene("e2e-transition-red", "E2E Transition Red", red),
            "e2e-transition-red",
        ),
        (
            transition_scene("e2e-transition-blue", "E2E Transition Blue", blue),
            "e2e-transition-blue",
        ),
    ];
    for (document, expected_id) in &documents {
        let loaded = app.dispatch(
            "scenes/loadSceneFromJson",
            json!({ "scene": document, "apply": false, "persist": false }),
        );
        assert_eq!(
            loaded["id"],
            json!(expected_id),
            "loadSceneFromJson returns the imported Scene: {loaded}"
        );
    }
    let state = app.state();
    let scenes = state["scenes"].as_array().expect("scenes array");
    for (_, expected_id) in &documents {
        assert!(
            scenes.iter().any(|scene| scene["id"] == json!(expected_id)),
            "state contains the loaded Scene {expected_id}: {state}"
        );
    }

    app.dispatch(
        "scenes/updatePerformance",
        json!({ "config": { "allowedTransitions": ["None"], "transitionSeconds": 3 } }),
    );
    app.dispatch(
        "scenes/setSceneStandalone",
        json!({ "sceneId": "e2e-transition-blue", "standalone": true }),
    );

    app.dispatch(
        "scenes/applyScene",
        json!({ "sceneId": "e2e-transition-red" }),
    );
    std::thread::sleep(Duration::from_millis(200));

    let source_path = app.temp_dir().join("crossfade-source.png");
    let source_info = app.screenshot(&source_path, None, None);
    let source = load_rgba(&source_path);
    let (width, height) = source.dimensions();
    assert_eq!(
        source_info["width"],
        json!(width),
        "screenshot response matches the decoded width: {source_info}"
    );
    assert_eq!(
        source_info["height"],
        json!(height),
        "screenshot response matches the decoded height: {source_info}"
    );
    let source_rgb = centre_rgb(&source);
    eprintln!("crossfade source frame {width}x{height} centre {source_rgb:?}");
    assert!(
        source_rgb[0] > 200 && source_rgb[2] < 50,
        "the applied source Scene renders a red centre: {source_rgb:?}"
    );

    let is_ghost =
        |group: &Value| group.get("transitionGhost").and_then(Value::as_bool) == Some(true);

    let applied_at = Instant::now();
    let apply_result = app.dispatch(
        "scenes/applySceneRow",
        json!({ "sceneId": "e2e-transition-blue", "rowIndex": 0 }),
    );
    eprintln!("scenes/applySceneRow -> {apply_result}");

    let start_deadline = applied_at + Duration::from_millis(500);
    loop {
        let state = app.state();
        let groups = state["groups"].as_array().expect("groups array");
        let has_ghost = groups.iter().any(|group| {
            is_ghost(group)
                && group.get("sceneId").and_then(Value::as_str) == Some("e2e-transition-red")
        });
        let fading_in = groups.iter().any(|group| {
            !is_ghost(group)
                && group.get("sceneId").and_then(Value::as_str) == Some("e2e-transition-blue")
                && group
                    .get("alpha")
                    .and_then(Value::as_f64)
                    .is_some_and(|alpha| alpha > 0.0 && alpha < 1.0)
        });
        if has_ghost && fading_in {
            break;
        }
        assert!(
            Instant::now() < start_deadline,
            "entering standalone blue starts a crossfade with a red ghost and fading-in blue within 500 ms (ghost={has_ghost}, fading_in={fading_in}): {state}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }

    let mid_target = applied_at + Duration::from_millis(850);
    if let Some(remaining) = mid_target.checked_duration_since(Instant::now()) {
        std::thread::sleep(remaining);
    }
    let mid_path = app.temp_dir().join("crossfade-mid.png");
    app.screenshot(&mid_path, None, None);
    let mid = load_rgba(&mid_path);
    let mid_rgb = centre_rgb(&mid);
    let mid_state = app.state();
    let mid_groups = mid_state["groups"].as_array().expect("groups array");
    assert!(
        mid_groups.iter().any(|group| {
            is_ghost(group)
                && group.get("sceneId").and_then(Value::as_str) == Some("e2e-transition-red")
        }),
        "the red ghost is alive when the mid-fade frame is captured: {mid_state}"
    );
    assert!(
        mid_groups.iter().any(|group| {
            !is_ghost(group)
                && group.get("sceneId").and_then(Value::as_str) == Some("e2e-transition-blue")
                && group
                    .get("alpha")
                    .and_then(Value::as_f64)
                    .is_some_and(|alpha| alpha > 0.0 && alpha < 1.0)
        }),
        "the incoming blue Group is mid-fade when the mid frame is captured: {mid_state}"
    );
    eprintln!("crossfade mid frame centre {mid_rgb:?}");

    let settle_deadline = Instant::now() + Duration::from_secs(12);
    let settled_state = loop {
        let state = app.state();
        let groups = state["groups"].as_array().expect("groups array");
        if !groups.iter().any(is_ghost) {
            break state;
        }
        assert!(
            Instant::now() < settle_deadline,
            "the standalone crossfade settles within 12 s: {state}"
        );
        std::thread::sleep(Duration::from_millis(100));
    };
    let settled_groups = settled_state["groups"].as_array().expect("groups array");
    let live_scene_groups: Vec<&Value> = settled_groups
        .iter()
        .filter(|group| !is_ghost(group) && group.get("sceneId").and_then(Value::as_str).is_some())
        .collect();
    assert!(
        !live_scene_groups.is_empty()
            && live_scene_groups.iter().all(|group| {
                group.get("sceneId").and_then(Value::as_str) == Some("e2e-transition-blue")
            }),
        "only blue target Scene Groups remain live after settling: {settled_state}"
    );
    assert!(
        !settled_groups.iter().any(|group| {
            group.get("sceneId").and_then(Value::as_str) == Some("e2e-transition-red")
        }),
        "no red source Scene Groups remain after settling: {settled_state}"
    );

    let target_path = app.temp_dir().join("crossfade-target.png");
    app.screenshot(&target_path, None, None);
    let target = load_rgba(&target_path);
    let target_rgb = centre_rgb(&target);
    let mid_vs_source = mean_rgb_diff(&mid, &source);
    let mid_vs_target = mean_rgb_diff(&mid, &target);
    let target_vs_source = mean_rgb_diff(&target, &source);
    eprintln!(
        "crossfade frames {width}x{height}: source {source_rgb:?}, mid {mid_rgb:?}, target {target_rgb:?}; \
         mean RGB diff mid-source {mid_vs_source:.2}, mid-target {mid_vs_target:.2}, target-source {target_vs_source:.2}"
    );

    let mid_r = i32::from(mid_rgb[0]);
    let mid_b = i32::from(mid_rgb[2]);
    let source_r = i32::from(source_rgb[0]);
    let source_b = i32::from(source_rgb[2]);
    let target_r = i32::from(target_rgb[0]);
    let target_b = i32::from(target_rgb[2]);
    assert!(
        mid_r < source_r - 30
            && mid_r > target_r + 30
            && mid_b > source_b + 20
            && mid_b < target_b - 60
            && mid_r > 40
            && mid_b > 15,
        "mid-fade centre blends red into blue: mid {mid_rgb:?}, source {source_rgb:?}, target {target_rgb:?}"
    );
    assert!(
        mid_r > mid_b,
        "outgoing red still dominates mid-fade: mid {mid_rgb:?}, source {source_rgb:?}, target {target_rgb:?}"
    );
    assert!(
        mid_vs_source > 10.0 && mid_vs_target > 20.0,
        "mid-fade frame differs from both endpoints: mid-source {mid_vs_source:.2}, mid-target {mid_vs_target:.2}, source {source_rgb:?}, mid {mid_rgb:?}, target {target_rgb:?}"
    );
    assert!(
        target_rgb[2] > 200 && target_rgb[0] < 50,
        "settled target centre is blue: target {target_rgb:?}, source {source_rgb:?}, mid {mid_rgb:?}"
    );
    assert!(
        target_vs_source > 40.0,
        "settled target differs strongly from the source: target-source {target_vs_source:.2}, source {source_rgb:?}, target {target_rgb:?} ({width}x{height})"
    );

    app.quit();
    app.assert_exit(0);
}
