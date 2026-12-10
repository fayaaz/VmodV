//! Real-binary coverage for engine/status fixes and dispatch actions that had
//! no process-level test: published FPS metrics (18ae07e4), timing units
//! (f610d08b), Scene capture actions (bda55128), smoothing ids (72c49c1d) and
//! checkbox coercion on snapshot restore (fc8371c4).
//!
//! Run with:
//!
//! ```text
//! make engine-test ARGS="-p modv-app --test e2e_engine_status -- --test-threads=1"
//! ```

#![cfg(unix)] // the control harness uses a Unix-domain socket

mod e2e;

use std::fs;
use std::io::Read;
use std::os::unix::net::UnixListener;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use e2e::VmodvHarness;

fn seed_scenes(user_data: &Path, scenes: Vec<Value>, performance: Value) {
    let document = json!({
        "version": 1,
        "defaultsSeeded": true,
        "defaultsVersion": 21,
        "seededDefaultScenes": [],
        "scenes": scenes,
        "performance": performance,
    });
    fs::write(
        user_data.join("scenes.json"),
        serde_json::to_string_pretty(&document).unwrap(),
    )
    .expect("write the seeded scenes.json");
}

fn group(id: &str, name: &str, modules: &[&str]) -> Value {
    json!({
        "id": id,
        "name": name,
        "hidden": false,
        "modules": modules,
        "enabled": 1,
        "alpha": 1,
        "inherit": false,
        "inheritFrom": -1,
        "pipeline": false,
        "clearing": true,
        "compositeOperation": "normal",
    })
}

fn module(id: &str, name: &str) -> Value {
    json!({
        "$id": id,
        "$moduleName": name,
        "meta": { "name": name, "enabled": true },
        "props": {},
        "data": {},
        "$props": {},
    })
}

fn scene(id: &str, name: &str, groups: Vec<Value>, modules: Value) -> Value {
    json!({
        "id": id,
        "name": name,
        "enabled": true,
        "groups": groups,
        "modules": modules,
        "inputs": {
            "focusedInput": { "id": null, "title": null },
            "inputs": {},
            "inputLinks": {},
        },
        "expressions": { "assignments": {} },
        "tweens": [],
        "midi": {},
    })
}

fn scene_with_id<'a>(state: &'a Value, scene_id: &str) -> Option<&'a Value> {
    state["scenes"]
        .as_array()?
        .iter()
        .find(|scene| scene["id"] == json!(scene_id))
}

fn live_cell_groups<'a>(state: &'a Value, scene_id: &str, row: usize) -> Vec<&'a Value> {
    state["groups"]
        .as_array()
        .expect("groups array")
        .iter()
        .filter(|group| group["sceneId"] == json!(scene_id) && group["sceneRow"] == json!(row))
        .collect()
}

fn read_scenes_file(user_data: &Path) -> Value {
    let path = user_data.join("scenes.json");
    let text = fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("read {}: {error}", path.display()));
    serde_json::from_str(&text)
        .unwrap_or_else(|error| panic!("{} is not JSON: {error}", path.display()))
}

fn no_transition(app: &mut VmodvHarness) {
    app.dispatch(
        "scenes/updatePerformance",
        json!({ "config": {
            "enabled": false,
            "allowedTransitions": ["None"],
            "transitionSeconds": 0.1,
            "order": "in-order",
        }}),
    );
}

/// 18ae07e4: the status bar used to show 0 FPS / 0x0 because the preview
/// metrics were never published. The socket snapshot must carry live values.
#[test]
fn runtime_status_reports_the_real_fps_and_resolution() {
    let mut app = VmodvHarness::builder().width(640).height(360).spawn();
    app.wait_ready();
    let state = app.wait_for_state(Duration::from_secs(30), |state| {
        state["runtime"]["fps"].as_f64().unwrap_or(0.0) > 0.0
            && state["runtime"]["frameMs"].as_f64().unwrap_or(0.0) > 0.0
            && state["runtime"]["frames"].as_u64().unwrap_or(0) > 0
    });
    let resolution = state["runtime"]["resolution"]
        .as_array()
        .expect("the compositor resolution is published");
    assert!(
        resolution.len() == 2
            && resolution[0].as_u64().unwrap_or(0) > 0
            && resolution[1].as_u64().unwrap_or(0) > 0,
        "the compositor resolution is published: {state}"
    );
    assert_eq!(
        state["runtime"]["window"],
        json!([640, 360]),
        "the window size is published: {state}"
    );
    assert!(
        state["audio"]["sampleRate"].as_f64().unwrap_or(0.0) > 0.0,
        "the analyser exposes its sample rate: {state}"
    );
    assert!(
        state["audio"].get("captureRate").is_some(),
        "the real (or unavailable) audio capture rate is published: {state}"
    );

    app.quit();
    app.assert_exit(0);
}

/// f610d08b: switching the Scene timing unit converts the global config and
/// every per-Scene override, and the unit survives a restart.
#[test]
fn switching_the_timing_unit_converts_and_persists_it() {
    let root = e2e::temp_root("vmodv-e2e-timing-unit");
    let user_data = root.join("userData");
    fs::create_dir_all(&user_data).expect("create userData");
    let mut timed = scene(
        "scene-a",
        "Timed Scene",
        vec![group("a-group", "Background", &["a-ball"])],
        json!({ "a-ball": module("a-ball", "Ball") }),
    );
    timed["timingOverride"] = json!(true);
    timed["minSeconds"] = json!(1);
    timed["maxSeconds"] = json!(3);
    seed_scenes(
        &user_data,
        vec![timed],
        json!({
            "enabled": false,
            "timingUnit": "seconds",
            "minSeconds": 8,
            "maxSeconds": 24,
            "transitionSeconds": 2,
            "rowNames": [],
        }),
    );

    let mut first = VmodvHarness::builder()
        .width(640)
        .height(360)
        .user_data(&user_data)
        .spawn();
    first.wait_ready();
    first.dispatch("beats/SET_BPM", json!({ "bpm": 120 }));

    let config = first.dispatch("scenes/setTimingUnit", json!({ "unit": "bars" }));
    assert_eq!(config["timingUnit"], json!("bars"), "{config}");
    assert_eq!(
        config["minSeconds"],
        json!(4),
        "8 s at 120 BPM is 4 bars: {config}"
    );
    assert_eq!(config["maxSeconds"], json!(12), "{config}");
    let state = first.state();
    let converted = scene_with_id(&state, "scene-a").expect("the timed Scene");
    assert_eq!(converted["minSeconds"], json!(0.5), "{converted}");
    assert_eq!(converted["maxSeconds"], json!(1.5), "{converted}");
    assert_eq!(state["performance"]["timingUnit"], json!("bars"));

    first.quit();
    first.assert_exit(0);
    assert_eq!(
        read_scenes_file(&user_data)["performance"]["timingUnit"],
        json!("bars"),
        "the unit is saved to scenes.json"
    );

    let mut second = VmodvHarness::builder()
        .width(640)
        .height(360)
        .user_data(&user_data)
        .spawn();
    second.wait_ready();
    assert_eq!(
        second.state()["performance"]["timingUnit"],
        json!("bars"),
        "the unit is hydrated by the next process"
    );
    second.quit();
    second.assert_exit(0);
    let _ = fs::remove_dir_all(root);
}

/// bda55128 / c06bfb1f: capturing the live stack into a Scene and saving the
/// current stack as a new Scene were dispatch wildcards before the rewrite.
#[test]
fn live_state_capture_and_save_current_as_scene_work_over_the_socket() {
    let root = e2e::temp_root("vmodv-e2e-scene-capture");
    let user_data = root.join("userData");
    fs::create_dir_all(&user_data).expect("create userData");
    seed_scenes(
        &user_data,
        vec![scene(
            "scene-a",
            "Capture Source",
            vec![group("a-group", "Background", &["a-ball"])],
            json!({ "a-ball": module("a-ball", "Ball") }),
        )],
        json!({ "enabled": false, "rowNames": [] }),
    );

    let mut app = VmodvHarness::builder()
        .width(640)
        .height(360)
        .user_data(&user_data)
        .spawn();
    app.wait_ready();
    no_transition(&mut app);
    app.dispatch("scenes/applyScene", json!({ "sceneId": "scene-a" }));
    let state = app.wait_for_state(Duration::from_secs(30), |state| {
        live_cell_groups(state, "scene-a", 0).len() == 1
    });
    let live_id = live_cell_groups(&state, "scene-a", 0)[0]["id"]
        .as_str()
        .expect("the live Group id")
        .to_string();

    let captured = app.dispatch(
        "scenes/captureLiveStateToScene",
        json!({ "sceneId": "scene-a" }),
    );
    assert!(
        captured.get("error").is_none(),
        "the live rows are captured: {captured}"
    );
    // The capture records the live stack in canonical visual order: the
    // shell's free default Group sits in Layer 0 ahead of the Scene's
    // stamped Group, so the live Group is found by id rather than assumed
    // to be first.
    let captured_live = captured["scene"]["layers"][0]["groups"]
        .as_array()
        .expect("captured Layer 0 groups")
        .iter()
        .find(|group| group["id"] == json!(live_id))
        .expect("the captured Scene holds the live Group");
    assert!(
        captured_live["modules"]
            .as_array()
            .is_some_and(|modules| !modules.is_empty()),
        "the captured live Group keeps its Modules: {captured}"
    );

    let saved = app.dispatch(
        "scenes/saveCurrentAsScene",
        json!({ "name": "E2E Snapshot" }),
    );
    let saved_id = saved["id"]
        .as_str()
        .expect("saveCurrentAsScene returns the new Scene")
        .to_string();
    assert_eq!(saved["name"], json!("E2E Snapshot"), "{saved}");
    let state = app.wait_for_state(Duration::from_secs(20), |state| {
        state["scenes"]
            .as_array()
            .is_some_and(|scenes| scenes.iter().any(|scene| scene["id"] == json!(saved_id)))
    });
    assert_eq!(
        scene_with_id(&state, &saved_id).expect("the saved Scene")["name"],
        json!("E2E Snapshot")
    );

    app.quit();
    app.assert_exit(0);
    let _ = fs::remove_dir_all(root);
}

/// 72c49c1d: the string-payload smoothing-id actions bypass the object-only
/// dispatch view. A typo there would silently register nothing, so drive both
/// actions over the socket and check the minted ids are distinct.
#[test]
fn smoothing_id_actions_accept_their_string_payloads() {
    let mut app = VmodvHarness::builder().width(640).height(360).spawn();
    app.wait_ready();

    let first = app.dispatch("meyda/getSmoothingId", json!({}));
    let second = app.dispatch("meyda/getSmoothingId", json!({}));
    let id = first.as_str().expect("getSmoothingId returns an id");
    assert!(
        !id.is_empty() && first != second,
        "each id is unique: {first}, {second}"
    );
    assert_eq!(
        app.dispatch("meyda/removeSmoothingId", json!(id)),
        Value::Null,
        "the string payload is accepted without an object wrapper"
    );

    app.quit();
    app.assert_exit(0);
}

/// fc8371c4 (restore path): saved snapshots written when the legacy UI
/// committed 1/0 for a Module's `enabled` meta must hydrate as real booleans.
#[test]
fn numeric_module_meta_in_a_saved_snapshot_hydrates_as_booleans() {
    let root = e2e::temp_root("vmodv-e2e-snapshot-flags");
    let user_data = root.join("userData");
    fs::create_dir_all(&user_data).expect("create userData");
    let snapshot = json!({
        "groups": [],
        "modules": {
            "m-on": {
                "$id": "m-on", "$moduleName": "Bands",
                "meta": { "name": "Bands", "enabled": 1 },
                "props": {}, "data": {}, "$props": {},
            },
            "m-off": {
                "$id": "m-off", "$moduleName": "Ball",
                "meta": { "name": "Ball", "enabled": 0 },
                "props": {}, "data": {}, "$props": {},
            },
        },
        "inputs": {},
        "expressions": {},
        "tweens": [],
        "midi": {},
    });
    fs::write(
        user_data.join("engine-state.json"),
        serde_json::to_string_pretty(&snapshot).unwrap(),
    )
    .expect("write the saved snapshot");

    let mut app = VmodvHarness::builder()
        .width(640)
        .height(360)
        .user_data(&user_data)
        .spawn();
    app.wait_ready();
    let state = app.wait_for_state(Duration::from_secs(20), |state| {
        state["modules"]["m-on"]["meta"]["enabled"].is_boolean()
            && state["modules"]["m-off"]["meta"]["enabled"].is_boolean()
    });
    assert_eq!(
        state["modules"]["m-on"]["meta"]["enabled"],
        json!(true),
        "{state}"
    );
    assert_eq!(
        state["modules"]["m-off"]["meta"]["enabled"],
        json!(false),
        "{state}"
    );

    app.quit();
    app.assert_exit(0);
    let _ = fs::remove_dir_all(root);
}

/// APP-01: a control-socket bind failure must terminate the windowed event loop
/// and return a non-zero exit instead of leaving `modv-engine` running forever.
#[test]
fn control_socket_bind_failure_exits_within_timeout() {
    let root = e2e::temp_root("vmodv-engine-bind-failure");
    let user_data = root.join("userData");
    let home = root.join("home");
    let runtime_dir = root.join("runtime");
    fs::create_dir_all(&user_data).expect("create userData");
    fs::create_dir_all(&home).expect("create home");
    fs::create_dir_all(&runtime_dir).expect("create runtime dir");

    let socket_path = root.join("control.sock");
    let _bound_socket =
        UnixListener::bind(&socket_path).expect("pre-bind the engine's control socket");
    let display = e2e::TestDisplay::ensure(&root);

    let mut command = Command::new(env!("CARGO_BIN_EXE_modv-engine"));
    command
        .arg("--socket")
        .arg(&socket_path)
        .arg("--width")
        .arg("320")
        .arg("--height")
        .arg("180")
        .env("MODV_USER_DATA", &user_data)
        .env("HOME", &home)
        .env("XDG_RUNTIME_DIR", &runtime_dir)
        .env("RUST_BACKTRACE", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for key in [
        "MODV_AUDIO_SOURCE",
        "MODV_AUDIO_DEVICE",
        "MODV_ISF_DIR",
        "MODV_USER_ISF_DIR",
        "MODV_MEDIA_DIR",
        "MODV_ENGINE",
        "MODV_UI",
    ] {
        command.env_remove(key);
    }
    display.apply(&mut command);

    let mut guard = ChildKillGuard(command.spawn().unwrap_or_else(|error| {
        panic!(
            "could not launch {}: {error}",
            env!("CARGO_BIN_EXE_modv-engine")
        )
    }));
    let mut stdout = guard.0.stdout.take().expect("capture engine stdout");
    let mut stderr = guard.0.stderr.take().expect("capture engine stderr");
    let stdout_reader = thread::spawn(move || {
        let mut output = Vec::new();
        stdout.read_to_end(&mut output).expect("read engine stdout");
        output
    });
    let stderr_reader = thread::spawn(move || {
        let mut output = Vec::new();
        stderr.read_to_end(&mut output).expect("read engine stderr");
        output
    });

    let deadline = Instant::now() + Duration::from_secs(20);
    let status = loop {
        if let Some(status) = guard.0.try_wait().expect("poll modv-engine") {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = guard.0.kill();
            let _ = guard.0.wait();
            let stdout = stdout_reader.join().expect("join engine stdout reader");
            let stderr = stderr_reader.join().expect("join engine stderr reader");
            panic!(
                "modv-engine did not exit after a control-socket bind failure (startup hang)\n\
                 --- stdout ---\n{}\n--- stderr ---\n{}",
                String::from_utf8_lossy(&stdout),
                String::from_utf8_lossy(&stderr)
            );
        }
        thread::sleep(Duration::from_millis(25));
    };

    let stdout = stdout_reader.join().expect("join engine stdout reader");
    let stderr = stderr_reader.join().expect("join engine stderr reader");
    let output = format!(
        "--- stdout ---\n{}\n--- stderr ---\n{}",
        String::from_utf8_lossy(&stdout),
        String::from_utf8_lossy(&stderr)
    );
    assert!(
        !status.success(),
        "modv-engine must exit non-zero after a control-socket bind failure ({status})\n{output}"
    );
    assert!(
        output.contains("could not bind control socket"),
        "modv-engine must fail for the control-socket bind, not display/adapter startup\n{output}"
    );

    let _ = fs::remove_dir_all(root);
}

struct ChildKillGuard(Child);

impl Drop for ChildKillGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
