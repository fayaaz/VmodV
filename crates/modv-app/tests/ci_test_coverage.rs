//! REL-03: guard CI coverage for every top-level modv-app integration target.
//!
//! Clippy compiles integration test targets, but compilation is not execution:
//! licence, removed-content, release and packaging guards can rot unnoticed if
//! CI never runs them. This fast text/filesystem check derives the target stems
//! from `crates/modv-app/tests/*.rs` and requires each one to be selected by
//! an explicit `--test` argument in a Makefile recipe (`test-static-guards` or
//! `test-e2e-vmodv`). Both `.github/workflows/vmodv.yml` and `release.yml`
//! must invoke those recipes so the list has a single source of truth and PR
//! CI and release validation cannot drift apart.
//!
//! Run with:
//!
//! ```text
//! make engine-test ARGS="-p modv-app --test ci_test_coverage -- --test-threads=1"
//! ```

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

fn repo_root() -> PathBuf {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    root.canonicalize().unwrap_or(root)
}

fn read_text(path: &Path) -> String {
    fs::read_to_string(path)
        .unwrap_or_else(|error| panic!("cannot read {}: {error}", path.display()))
}

/// Active lines: no blanks, no comments (`#` starts one even mid-line, so a
/// commented-out `--test` cannot fake coverage). Makefile lines are limited to
/// recipes, where the cargo invocation actually lives.
fn active_lines(contents: &str, recipes_only: bool) -> impl Iterator<Item = &str> {
    contents
        .lines()
        .filter(move |line| {
            (!recipes_only || line.starts_with('\t'))
                && !line.trim().is_empty()
                && !line.trim_start().starts_with('#')
        })
        .map(|line| line.split('#').next().unwrap_or_default())
}

/// The tab-indented recipe body of a Makefile rule, including the target name
/// itself only as the anchor. Target-specific variable assignments such as
/// `test-e2e-vmodv: DOCKER_RUN_ARGS += $(GUI_RUN_ARGS)` also start with the
/// target name but are not the rule; skipping them keeps the guard on the real
/// recipe instead of an empty body.
fn recipe_for(makefile: &str, target: &str) -> String {
    let rule = format!("{target}:");
    let lines: Vec<&str> = makefile.lines().collect();
    let start = lines
        .iter()
        .position(|line| line.starts_with(&rule) && !line.contains("+="))
        .unwrap_or_else(|| panic!("Makefile has no `{target}` rule"));
    let recipe = lines[start + 1..]
        .iter()
        .take_while(|line| line.starts_with('\t'))
        .copied()
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        !recipe.is_empty(),
        "Makefile's `{target}` rule has no recipe body"
    );
    recipe
}

/// Every `--test <target>` selected on an active line.
fn selected_targets(contents: &str, recipes_only: bool) -> BTreeSet<String> {
    active_lines(contents, recipes_only)
        .flat_map(|line| {
            let tokens = line.split_whitespace().collect::<Vec<_>>();
            tokens
                .windows(2)
                .filter(|pair| pair[0] == "--test")
                .map(|pair| {
                    pair[1]
                        .trim_matches(|ch| matches!(ch, '"' | '\'' | ',' | ';'))
                        .to_owned()
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

/// The body of an `on:` trigger, bounded by the next top-level trigger key.
fn trigger_block(contents: &str, trigger: &str) -> String {
    let lines: Vec<&str> = contents.lines().collect();
    let key = format!("  {trigger}:");
    let start = lines
        .iter()
        .position(|line| *line == key)
        .unwrap_or_else(|| panic!("no `{trigger}` trigger found"));
    lines
        .iter()
        .skip(start + 1)
        .take_while(|line| {
            let top_level = line.starts_with("  ") && !line.starts_with("   ");
            !(top_level && line.contains(':'))
        })
        .copied()
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn main_push_validation_skips_docs_only_commits() {
    // release.yml's four validation jobs run workspace, lint/app, renderer/GPU
    // and e2e suites on every main push. Without a path filter a docs-only
    // commit pays for that full run, which the old vmodv.yml job avoided.
    let root = repo_root();
    let release = read_text(&root.join(".github/workflows/release.yml"));
    let push = trigger_block(&release, "push");
    assert!(
        push.contains("paths:"),
        "release.yml's push trigger has no path filter: docs-only main pushes \
         run the full lint/guard/e2e suite"
    );
    for path in [
        "'.github/workflows/**'",
        "'crates/**'",
        "'resources/**'",
        "'tools/**'",
        "'Makefile'",
        "'Dockerfile'",
    ] {
        assert!(
            push.contains(path),
            "release.yml's push filter must include {path} so changes to that \
             tree still trigger validation; got:\n{push}"
        );
    }
}

#[test]
fn workflow_only_changes_trigger_ci_validation() {
    // Without workflow files in vmodv.yml's path filters, a PR touching only
    // release.yml would skip lint and the guards entirely.
    let root = repo_root();
    let workflow = read_text(&root.join(".github/workflows/vmodv.yml"));
    let hits = active_lines(&workflow, false)
        .filter(|line| line.trim() == "- '.github/workflows/**'")
        .count();
    assert_eq!(
        hits, 2,
        "vmodv.yml must list `.github/workflows/**` in both the push and \
         pull_request path filters so workflow-only changes are linted and \
         tested; found {hits} entries"
    );
}

/// The body of a named job in a workflow, bounded by the next job key.
fn job_block(contents: &str, job: &str) -> String {
    let key = format!("  {job}:");
    let lines: Vec<&str> = contents.lines().collect();
    let start = lines
        .iter()
        .position(|line| *line == key)
        .unwrap_or_else(|| panic!("no `{job}` job in workflow"));
    let mut end = lines.len();
    for (offset, line) in lines.iter().enumerate().skip(start + 1) {
        if line.starts_with("  ") && !line.starts_with("   ") && line.contains(':') {
            end = offset;
            break;
        }
    }
    lines[start + 1..end].join("\n")
}

#[test]
fn gpu_shader_tests_run_serially_in_the_renderer_job() {
    let root = repo_root();
    let makefile = read_text(&root.join("Makefile"));
    let shader_recipe = active_lines(&makefile, true)
        .find(|line| {
            line.contains("run-cargo-test,test")
                && line.contains("-p modv-renderers")
                && line.contains("test_gpu")
        })
        .unwrap_or_else(|| {
            panic!("Makefile must expose a `test-shader-gpu` recipe that runs the GPU shader tests")
        });
    assert!(
        shader_recipe.contains("--test-threads=1"),
        "Makefile's `test-shader-gpu` recipe must include `--test-threads=1`: GPU shader \
         tests share one lavapipe device and parallel execution is a known flake source"
    );

    // `test-e2e-vmodv` owns the cargo invocation rather than delegating, so pin
    // its recipe directly: the suites share a virtual display and lavapipe GPU.
    let e2e_recipe = recipe_for(&makefile, "test-e2e-vmodv");
    assert!(
        active_lines(&e2e_recipe, true).any(|line| line.contains("--test-threads=1")),
        "Makefile's `test-e2e-vmodv` recipe must include `--test-threads=1`: e2e tests \
         share one lavapipe device and virtual displays, so serial execution is required"
    );

    // The renderer suite is sharded across parallel matrix jobs: each shard
    // still runs serially inside its own runner (`--test-threads=1` in every
    // shard's args), so no runner ever executes two lavapipe suites at once,
    // but the shards no longer queue behind each other on one runner.
    for (name, file, renderer_job, e2e_job) in [
        ("vmodv.yml", "vmodv.yml", "renderers", "e2e"),
        (
            "release.yml",
            "release.yml",
            "validate-renderers",
            "validate-e2e",
        ),
    ] {
        let workflow = read_text(&root.join(".github/workflows").join(file));
        let renderers = job_block(&workflow, renderer_job);
        assert!(
            renderers.contains("make test-renderers-shard"),
            "{name}'s `{renderer_job}` job must run renderer shards via the \
             `test-renderers-shard` recipe"
        );
        for shard in [
            "point10::scene_tests::",
            "test_gpu_isf::",
            "test_gpu_render::",
            "--skip point10::scene_tests::",
            "--skip test_gpu_isf::",
            "--skip test_gpu_render::",
        ] {
            assert!(
                renderers.contains(shard),
                "{name}'s `{renderer_job}` shards must partition the suite by `{shard}`"
            );
        }
        assert_eq!(
            renderers.matches("--test-threads=1").count(),
            4,
            "{name}'s `{renderer_job}` must keep each of its four shards serial \
             (`--test-threads=1` per shard)"
        );
        assert!(
            !renderers.contains("make test-e2e-vmodv"),
            "{name}'s `{renderer_job}` job must not run e2e; it is a parallel job"
        );
        let e2e = job_block(&workflow, e2e_job);
        assert!(
            e2e.contains("make test-e2e-vmodv"),
            "{name}'s `{e2e_job}` job must run the real-binary suites"
        );
        assert!(
            !e2e.contains("make test-renderers") && !e2e.contains("make test-shader-gpu"),
            "{name}'s `{e2e_job}` job must not run renderer or shader suites"
        );
        let workspace_sweep = active_lines(&workflow, false)
            .find(|line| line.contains("engine-test ARGS=\"--workspace"))
            .unwrap_or_else(|| panic!("{name} must run the workspace tests with `--workspace`"));
        assert!(
            workspace_sweep.contains("--skip test_gpu"),
            "{name}'s workspace test step must `--skip test_gpu` so the dedicated \
             shader step does not run the same suite twice"
        );
        assert!(
            workspace_sweep.contains("--test-threads=4"),
            "{name}'s workspace test step must include `--test-threads=4` alongside \
             `--workspace` and `--skip test_gpu`: the `test_gpu` suites are owned \
             by the renderer job, and the GPU tests that remain here share one \
             engine per binary (see `gpu_test`/`graph_tests`), so they are safe \
             to run in parallel up to the runner's core count"
        );
    }
}

#[test]
fn workspace_tests_run_in_their_own_parallel_job() {
    let root = repo_root();
    for (name, file, workspace_job, app_job, renderer_job, e2e_job) in [
        (
            "vmodv.yml",
            "vmodv.yml",
            "workspace",
            "test",
            "renderers",
            "e2e",
        ),
        (
            "release.yml",
            "release.yml",
            "validate-workspace",
            "validate",
            "validate-renderers",
            "validate-e2e",
        ),
    ] {
        let workflow = read_text(&root.join(".github/workflows").join(file));
        let workspace = job_block(&workflow, workspace_job);
        let app = job_block(&workflow, app_job);
        let renderers = job_block(&workflow, renderer_job);
        let e2e = job_block(&workflow, e2e_job);

        assert!(
            workspace.contains("make engine-test ARGS=\"--workspace"),
            "{name}'s `{workspace_job}` job must own the workspace sweep"
        );
        assert!(
            !app.contains("engine-test ARGS=\"--workspace")
                && !renderers.contains("engine-test ARGS=\"--workspace")
                && !e2e.contains("engine-test ARGS=\"--workspace"),
            "{name} must not duplicate the workspace sweep in another test job"
        );
        assert!(
            !workspace.lines().any(|line| {
                let needs = line.trim_start().strip_prefix("needs:").unwrap_or_default();
                [app_job, renderer_job, e2e_job]
                    .iter()
                    .any(|job| needs.contains(job))
            }),
            "{name}'s workspace tests must run in parallel with the other test jobs"
        );
        let workspace_sweep = workspace
            .lines()
            .find(|line| line.contains("engine-test ARGS=\"--workspace"))
            .unwrap_or_else(|| panic!("{name} must run the workspace tests"));
        for required in [
            "--exclude modv-app",
            "--exclude modv-renderers",
            "--exclude modv-ui",
            "--skip test_gpu",
            "--test-threads=4",
        ] {
            assert!(
                workspace_sweep.contains(required),
                "{name}'s workspace sweep must contain `{required}`; got:\n{workspace_sweep}"
            );
        }
        // modv-ui's kittest suites build a fresh wgpu Instance per test
        // inside egui_kittest; parallel threads there segfault lavapipe
        // (observed locally), so the crate runs serial in its own step.
        let ui_step = workspace
            .lines()
            .find(|line| line.contains("-p modv-ui"))
            .unwrap_or_else(|| panic!("{name}'s workspace job must run modv-ui tests"));
        assert!(
            ui_step.contains("--test-threads=1"),
            "{name}'s modv-ui step must stay serial (`--test-threads=1`); got:\n{ui_step}"
        );

        assert!(
            app.contains("make engine-test ARGS=\"-p modv-app --lib"),
            "{name}'s `{app_job}` job must retain the modv-app unit tests"
        );
        assert!(
            app.contains("make test-static-guards"),
            "{name}'s `{app_job}` job must retain the static and packaging guards"
        );
        assert!(
            !workspace.contains("-p modv-app --lib")
                && !workspace.contains("make test-static-guards"),
            "{name}'s workspace job must not duplicate the app unit or guard suites"
        );
    }
}

#[test]
fn renderers_tests_run_in_their_own_parallel_job() {
    // Point10 volume simulations, ISF corpus checks and GPU shader units share
    // one lavapipe device, so each shard stays serial—but the suite is sharded
    // across parallel matrix runners, separate from lint/unit tests and the
    // real-binary e2e suites. The shards partition the crate by test-name
    // filter: scene tests, the two GPU mega-suites, and everything else.
    let root = repo_root();
    let makefile = read_text(&root.join("Makefile"));
    let recipe = recipe_for(&makefile, "test-renderers");
    assert!(
        recipe.contains("run-cargo-test") && recipe.contains("-p modv-renderers"),
        "Makefile must expose a `test-renderers` recipe that runs the whole crate \
         under the coverage wrapper; got:\n{recipe}"
    );
    assert!(
        recipe.contains("--test-threads=1"),
        "Makefile's `test-renderers` recipe must include `--test-threads=1`: the \
         renderers share one lavapipe device with the shader/e2e suites"
    );
    assert!(
        recipe.contains("--skip test_gpu"),
        "Makefile's `test-renderers` recipe must `--skip test_gpu` so the dedicated \
         shader step does not run the same tests twice"
    );
    let shard_recipe = recipe_for(&makefile, "test-renderers-shard");
    assert!(
        shard_recipe.contains("run-cargo-test")
            && shard_recipe.contains("-p modv-renderers")
            && shard_recipe.contains("$(SHARD_ARGS)"),
        "Makefile must expose a `test-renderers-shard` recipe that runs one \
         filtered partition of the crate under the coverage wrapper; got:\n{shard_recipe}"
    );

    for (name, file, renderer_job, test_job) in [
        ("vmodv.yml", "vmodv.yml", "renderers", "test"),
        (
            "release.yml",
            "release.yml",
            "validate-renderers",
            "validate",
        ),
    ] {
        let workflow = read_text(&root.join(".github/workflows").join(file));
        let renderers = job_block(&workflow, renderer_job);
        assert!(
            renderers.contains("make test-renderers-shard"),
            "{name}'s `{renderer_job}` job must own the renderer and GPU shader \
             suites via its shards"
        );
        for shard in ["scene-tests", "gpu-isf", "gpu-render", "rest"] {
            assert!(
                renderers.contains(&format!("shard: {shard}")),
                "{name}'s `{renderer_job}` matrix must define the `{shard}` shard"
            );
        }
        let test = job_block(&workflow, test_job);
        assert!(
            !test.contains("make test-renderers") && !test.contains("make test-shader-gpu"),
            "{name}'s `{test_job}` job must not duplicate the renderer suites"
        );
        let workspace_sweep = active_lines(&workflow, false)
            .find(|line| line.contains("engine-test ARGS=\"--workspace"))
            .unwrap_or_else(|| panic!("{name} must run the workspace tests with `--workspace`"));
        assert!(
            workspace_sweep.contains("--exclude modv-renderers"),
            "{name}'s workspace sweep must exclude modv-renderers now that its \
             own serial step runs in `{renderer_job}`; got:\n{workspace_sweep}"
        );
    }

    let release = read_text(&root.join(".github/workflows/release.yml"));
    let renderers = job_block(&release, "validate-renderers");
    assert!(
        renderers.contains("needs: version"),
        "release renderer validation must run on every main push, not only releases"
    );
    assert!(
        // Job-level keys sit at four spaces in the block; step-level `if:`
        // conditions (the matrix cache steps) are deeper and do not gate
        // the job on the release decision.
        !renderers.lines().any(|line| line.starts_with("    if:")),
        "release renderer validation must not be gated on should_release"
    );
}

#[test]
fn every_top_level_integration_target_runs_in_ci() {
    let root = repo_root();
    let tests_dir = root.join("crates/modv-app/tests");
    let targets = fs::read_dir(&tests_dir)
        .unwrap_or_else(|error| panic!("cannot read {}: {error}", tests_dir.display()))
        .filter_map(|entry| {
            let path = entry.expect("read integration test entry").path();
            if !path.is_file() || path.extension().and_then(|ext| ext.to_str()) != Some("rs") {
                return None;
            }
            Some(
                path.file_stem()
                    .and_then(|stem| stem.to_str())
                    .expect("UTF-8 integration test stem")
                    .to_owned(),
            )
        })
        .collect::<BTreeSet<_>>();

    let workflow = read_text(&root.join(".github/workflows/vmodv.yml"));
    assert!(
        active_lines(&workflow, false).any(|line| line.contains("make test-e2e-vmodv")),
        "REL-03: .github/workflows/vmodv.yml must invoke `make test-e2e-vmodv`; \
         otherwise integration targets listed only in that Makefile recipe never run in CI"
    );
    let release = read_text(&root.join(".github/workflows/release.yml"));
    for (name, text) in [("vmodv.yml", &workflow), ("release.yml", &release)] {
        assert!(
            active_lines(text, false).any(|line| line.contains("make test-static-guards")),
            "REL-03: {name} must invoke `make test-static-guards`; the static \
             guard `--test` list lives in that Makefile recipe so PR CI and \
             release validation cannot drift apart"
        );
        assert!(
            active_lines(text, false).any(|line| line.contains("make test-e2e-vmodv")),
            "REL-03: {name} must invoke `make test-e2e-vmodv` so the real-binary \
             suites run on that ref"
        );
    }
    let workflow_targets = selected_targets(&workflow, false);

    let makefile = read_text(&root.join("Makefile"));
    let makefile_targets = selected_targets(&makefile, true);
    let covered = workflow_targets
        .union(&makefile_targets)
        .cloned()
        .collect::<BTreeSet<_>>();

    let missing = targets.difference(&covered).cloned().collect::<Vec<_>>();
    assert!(
        missing.is_empty(),
        "REL-03: top-level crates/modv-app/tests/*.rs targets not executed by CI: \
         {missing:?}. Add `--test <name>` to the Makefile's `test-static-guards` \
         recipe (or `test-e2e-vmodv` for real-binary tests) — both workflows \
         invoke those recipes. Clippy compiling a test does not run it."
    );

    let unknown = covered.difference(&targets).cloned().collect::<Vec<_>>();
    assert!(
        unknown.is_empty(),
        "REL-03: `--test` targets in .github/workflows/vmodv.yml or Makefile \
         do not name existing top-level crates/modv-app/tests/*.rs files: {unknown:?}. \
         Fix the stale or misspelled target names."
    );
}
