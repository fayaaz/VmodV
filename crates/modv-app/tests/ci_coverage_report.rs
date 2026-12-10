//! REL-09: CI must publish a browsable line-coverage report.
//!
//! Independent Rust test jobs run their suites under `cargo llvm-cov`, upload
//! LCOV profiles, and a coverage job merges them into an HTML artifact. These
//! guards keep the toolchain, Makefile recipes and workflow topology together:
//! without all four, coverage is either unmeasured or measured but lost.
//!
//! Run with:
//!
//! ```text
//! make engine-test ARGS="-p modv-app --test ci_coverage_report -- --test-threads=1"
//! ```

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

/// The recipe lines of a named Makefile target (tab-indented, including
/// continuations), stopping at the next target or non-recipe line.
fn makefile_recipe(makefile: &str, target: &str) -> String {
    let mut recipe = String::new();
    let mut in_recipe = false;
    for line in makefile.lines() {
        if !in_recipe {
            if line.starts_with(&format!("{target}:")) {
                in_recipe = true;
            }
            continue;
        }
        if line.starts_with('\t') {
            recipe.push_str(line);
            recipe.push('\n');
        } else {
            break;
        }
    }
    assert!(
        !recipe.is_empty(),
        "Makefile target `{target}` not found or has no recipe"
    );
    recipe
}

/// The body of a named workflow job, bounded by the next job key.
fn job_block(contents: &str, job: &str) -> String {
    let lines: Vec<&str> = contents.lines().collect();
    let key = format!("  {job}:");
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

/// The `rust` stage of the Dockerfile, bounded by the next stage.
fn rust_stage(dockerfile: &str) -> &str {
    dockerfile
        .split("FROM base AS rust")
        .nth(1)
        .expect("Dockerfile has no `rust` stage")
        .split("\nFROM ")
        .next()
        .expect("cannot bound the `rust` stage")
}

#[test]
fn rust_toolchain_image_includes_coverage_tools() {
    let dockerfile = read_text(&repo_root().join("Dockerfile"));
    let rust_stage = rust_stage(&dockerfile);
    assert!(
        rust_stage.contains("llvm-tools-preview"),
        "the `rust` image must install the llvm-tools-preview component; \
         cargo-llvm-cov cannot merge profiles without it"
    );
    assert!(
        rust_stage.contains("cargo install cargo-llvm-cov"),
        "the `rust` image must install cargo-llvm-cov so CI coverage runs \
         need no network at test time"
    );
    assert!(
        rust_stage.contains("--version 0.9.2"),
        "cargo-llvm-cov must be pinned to a version that discovers Rust's \
         current unit-test binaries; older releases silently omit their coverage"
    );
}

#[test]
fn makefile_can_instrument_tests_and_build_the_report() {
    let makefile = read_text(&repo_root().join("Makefile"));
    assert!(
        makefile.contains("COVERAGE ?= 0"),
        "Makefile must expose a COVERAGE switch (off by default, on in CI)"
    );
    assert!(
        makefile.contains("llvm-cov --no-clean --lcov --output-path"),
        "the test wrapper must preserve earlier suites' instrumented binaries \
         and emit an LCOV profile for each instrumented run"
    );

    let recipe = makefile_recipe(&makefile, "coverage-report");
    assert!(
        recipe.contains("llvm-cov report"),
        "`coverage-report` must invoke `cargo llvm-cov report`"
    );
    assert!(
        recipe.contains("--html") && recipe.contains("--output-dir"),
        "`coverage-report` must write a browsable HTML report; got:\n{recipe}"
    );
    assert!(
        recipe.contains("--lcov") && recipe.contains("--output-path"),
        "`coverage-report` must also write LCOV for tooling; got:\n{recipe}"
    );
}

#[test]
fn pr_ci_measures_coverage_and_publishes_the_html_artifact() {
    let workflow = read_text(&repo_root().join(".github/workflows/vmodv.yml"));
    for (job, suites) in [
        ("workspace", &["make engine-test ARGS=\"--workspace"][..]),
        (
            "test",
            &[
                "make engine-test ARGS=\"-p modv-app --lib",
                "make test-static-guards",
            ][..],
        ),
        ("renderers", &["make test-renderers-shard"][..]),
        ("e2e", &["make test-e2e-vmodv"][..]),
    ] {
        let block = job_block(&workflow, job);
        assert!(
            block.contains("COVERAGE: \"1\""),
            "the `{job}` job must set COVERAGE=1 so its suites run under llvm-cov"
        );
        for suite in suites {
            assert!(block.contains(suite), "the `{job}` job must run `{suite}`");
        }
        assert!(
            block.contains("make coverage-lcov"),
            "the `{job}` job must upload its own LCOV profile"
        );
    }

    let coverage = job_block(&workflow, "coverage");
    for job in ["workspace", "test", "renderers", "e2e"] {
        assert!(
            coverage.contains(job),
            "the coverage job must depend on `{job}`"
        );
    }
    for (artifact, profile) in [
        ("vmodv-coverage-workspace", "coverage/profiles/workspace"),
        ("vmodv-coverage-test", "coverage/profiles/validate"),
        ("vmodv-coverage-e2e", "coverage/profiles/e2e"),
    ] {
        assert!(
            coverage.contains(artifact) && coverage.contains(profile),
            "the coverage job must download `{artifact}` into `{profile}`"
        );
    }
    for shard in ["scene-tests", "gpu-isf", "gpu-render", "rest"] {
        let (artifact, profile) = (
            format!("vmodv-coverage-renderers-{shard}"),
            format!("coverage/profiles/renderers/{shard}"),
        );
        assert!(
            coverage.contains(&artifact) && coverage.contains(&profile),
            "the coverage job must download `{artifact}` into `{profile}`"
        );
    }
    let merge = coverage
        .find("make coverage-merge")
        .expect("the coverage job must merge all four profiles");
    let summary = coverage
        .find("make coverage-summary")
        .expect("the coverage job must run the unit-coverage canary");
    assert!(merge < summary, "the canary must inspect the merged report");
    let upload = coverage
        .find("actions/upload-artifact@")
        .expect("the coverage job must upload the HTML artifact");
    assert!(
        merge < upload,
        "the HTML artifact must be uploaded after it is generated"
    );
    let upload_block = &coverage[upload..];
    assert!(
        upload_block.contains("coverage/html"),
        "the uploaded artifact must contain the HTML report directory"
    );
    assert!(
        upload_block.contains("if-no-files-found: error"),
        "a missing coverage report must fail the job, not silently upload nothing"
    );
}

#[test]
fn release_validation_jobs_publish_their_coverage_profiles() {
    // On main pushes vmodv.yml stands down, so the four independent release
    // validation jobs are the only source of coverage. Each instruments its
    // existing suites in place (no second test run) and publishes one LCOV.
    let release = read_text(&repo_root().join(".github/workflows/release.yml"));
    for job in [
        "validate-workspace",
        "validate",
        "validate-renderers",
        "validate-e2e",
    ] {
        let block = job_block(&release, job);
        assert!(
            block.contains("COVERAGE: \"1\""),
            "`{job}` must instrument its suites with COVERAGE=1"
        );
        assert!(
            block.contains("make coverage-lcov"),
            "`{job}` must produce an LCOV profile from its instrumented suites"
        );
        let upload = block
            .find("actions/upload-artifact@")
            .unwrap_or_else(|| panic!("`{job}` must upload its coverage profile"));
        let upload_block = &block[upload..];
        assert!(
            upload_block.contains("coverage/lcov.info"),
            "`{job}` must upload coverage/lcov.info, got:\n{upload_block}"
        );
        assert!(
            upload_block.contains("if-no-files-found: error"),
            "`{job}` must fail when its coverage profile is missing"
        );
    }
}

#[test]
fn release_merges_all_four_profiles_into_one_coverage_report() {
    let release = read_text(&repo_root().join(".github/workflows/release.yml"));
    let coverage = job_block(&release, "coverage");
    assert!(
        coverage.contains("needs:"),
        "the coverage job must wait for all validation legs"
    );
    for required in [
        "validate-workspace",
        "validate",
        "validate-renderers",
        "validate-e2e",
    ] {
        assert!(
            coverage.contains(required),
            "coverage job must depend on `{required}`"
        );
    }
    assert!(
        coverage.contains("actions/download-artifact@"),
        "the coverage job must download all four uploaded profiles"
    );
    for (artifact, profile) in [
        ("vmodv-coverage-workspace", "coverage/profiles/workspace"),
        ("vmodv-coverage-validate", "coverage/profiles/validate"),
        ("vmodv-coverage-e2e", "coverage/profiles/e2e"),
    ] {
        assert!(
            coverage.contains(artifact) && coverage.contains(profile),
            "the coverage job must download `{artifact}` into `{profile}`"
        );
    }
    for shard in ["scene-tests", "gpu-isf", "gpu-render", "rest"] {
        let (artifact, profile) = (
            format!("vmodv-coverage-renderers-{shard}"),
            format!("coverage/profiles/renderers/{shard}"),
        );
        assert!(
            coverage.contains(&artifact) && coverage.contains(&profile),
            "the coverage job must download `{artifact}` into `{profile}`"
        );
    }
    assert!(
        coverage.contains("make coverage-merge"),
        "the coverage job must merge the downloaded profiles with `make coverage-merge`"
    );
    assert!(
        coverage.contains("vmodv-coverage-html-main"),
        "the merged HTML report must be uploaded as `vmodv-coverage-html-main`"
    );
}

#[test]
fn makefile_merges_lcov_profiles_and_builds_html() {
    let makefile = read_text(&repo_root().join("Makefile"));
    let recipe = makefile_recipe(&makefile, "coverage-merge");
    assert!(
        recipe.contains("lcov") && recipe.contains("-a"),
        "`coverage-merge` must add multiple LCOV profiles; got:\n{recipe}"
    );
    assert!(
        recipe.contains("genhtml"),
        "`coverage-merge` must render the summed LCOV into browsable HTML; got:\n{recipe}"
    );
    assert!(
        recipe.contains("coverage/lcov.info") && recipe.contains("coverage/html"),
        "`coverage-merge` must read coverage/lcov.info and write coverage/html; got:\n{recipe}"
    );
    assert!(
        recipe.contains("coverage/profiles/workspace/lcov.info"),
        "`coverage-merge` must include the independent workspace profile"
    );
    for shard in ["scene-tests", "gpu-isf", "gpu-render", "rest"] {
        assert!(
            recipe.contains(&format!("coverage/profiles/renderers/{shard}/lcov.info")),
            "`coverage-merge` must include the independent renderer shard profile `{shard}`"
        );
    }
    assert!(
        makefile_recipe(&makefile, "coverage-lcov").contains("--lcov"),
        "release validation jobs need a cheap LCOV-only target"
    );
}

#[test]
fn every_coverage_recipe_creates_its_output_directory() {
    // `cargo llvm-cov report --output-path` fails with ENOENT on a fresh
    // runner if `coverage/` has not been created first. Local runs hid this
    // because the directory already existed from an earlier report.
    let makefile = read_text(&repo_root().join("Makefile"));
    for target in ["coverage-report", "coverage-lcov", "coverage-merge"] {
        let recipe = makefile_recipe(&makefile, target);
        assert!(
            recipe.contains("mkdir -p") && recipe.contains("coverage"),
            "`{target}` must create its output directory; got:\n{recipe}"
        );
    }
}

#[test]
fn coverage_reports_are_summarised_in_the_actions_job_summary() {
    // The Docker build steps already write their own job summary. Append a
    // short coverage table to the same summary so a reviewer can see the line
    // totals without downloading the HTML artifact.
    let root = repo_root();
    let makefile = read_text(&root.join("Makefile"));
    let recipe = makefile_recipe(&makefile, "coverage-summary");
    assert!(
        recipe.contains("coverage-summary.py") && recipe.contains("lcov.info"),
        "`coverage-summary` must render coverage/lcov.info; got:\n{recipe}"
    );
    assert!(
        root.join("tools/coverage-summary.py").is_file(),
        "tools/coverage-summary.py must exist so both workflows can share one summary"
    );

    for (name, file, job, produced_by) in [
        ("vmodv.yml", "vmodv.yml", "coverage", "make coverage-merge"),
        (
            "release.yml",
            "release.yml",
            "coverage",
            "make coverage-merge",
        ),
    ] {
        let workflow = read_text(&root.join(".github/workflows").join(file));
        let block = job_block(&workflow, job);
        let produced = block
            .find(produced_by)
            .unwrap_or_else(|| panic!("{name}'s `{job}` job must run `{produced_by}`"));
        let summary_line = block
            .lines()
            .find(|line| line.contains("make coverage-summary"))
            .unwrap_or_else(|| panic!("{name}'s `{job}` job must write a coverage summary"));
        assert!(
            summary_line.contains("$GITHUB_STEP_SUMMARY"),
            "{name}'s `{job}` job must append its coverage summary to \
             `$GITHUB_STEP_SUMMARY`, got:\n{summary_line}"
        );
        let summary = block
            .find("make coverage-summary")
            .unwrap_or_else(|| panic!("{name}'s `{job}` job must write a coverage summary"));
        assert!(
            produced < summary,
            "{name}'s `{job}` job summarises coverage before `{produced_by}` has \
             produced coverage/lcov.info"
        );
    }
}

#[test]
fn coverage_runs_keep_each_suites_instrumented_artifacts() {
    let makefile = read_text(&repo_root().join("Makefile"));
    assert!(
        makefile.contains("llvm-cov --no-clean --lcov --output-path"),
        "coverage test runs must preserve earlier suites' instrumented binaries; \
         cargo-llvm-cov cleans old coverage artifacts by default"
    );
    let clean = makefile_recipe(&makefile, "coverage-clean");
    assert!(
        clean.contains("llvm-cov clean") && clean.contains("--workspace"),
        "CI must clear stale coverage artifacts once before the first suite; got:\n{clean}"
    );
}

#[test]
fn ci_cleans_once_then_verifies_unit_test_coverage_was_retained() {
    let root = repo_root();
    let makefile = read_text(&root.join("Makefile"));
    let pr = read_text(&root.join(".github/workflows/vmodv.yml"));
    for (job, first_suite) in [
        ("workspace", "make engine-test ARGS=\"--workspace"),
        ("test", "make engine-test ARGS=\"-p modv-app --lib"),
        ("renderers", "make test-renderers-shard"),
        ("e2e", "make test-e2e-vmodv"),
    ] {
        let block = job_block(&pr, job);
        let clean = block
            .find("make coverage-clean")
            .unwrap_or_else(|| panic!("PR `{job}` must start from a clean coverage target"));
        let first = block
            .find(first_suite)
            .unwrap_or_else(|| panic!("PR `{job}` must run `{first_suite}`"));
        assert!(
            clean < first,
            "PR `{job}` must clean coverage artifacts before its first suite"
        );
    }
    let pr_coverage = job_block(&pr, "coverage");
    let pr_merge = pr_coverage
        .find("make coverage-merge")
        .expect("PR coverage must merge all four profiles");
    let pr_canary = pr_coverage
        .find("make coverage-summary")
        .expect("PR coverage must prove that unit-test coverage survived");
    assert!(
        pr_merge < pr_canary,
        "the unit-coverage canary must inspect the finished LCOV report"
    );
    let summary_recipe = makefile_recipe(&makefile, "coverage-summary");
    assert!(
        summary_recipe.contains("--require-function-hit snapshot_to_frame"),
        "the shared coverage summary must run the unit-test retention canary"
    );

    let release = read_text(&root.join(".github/workflows/release.yml"));
    for (job, first_suite) in [
        ("validate-workspace", "make engine-test ARGS=\"--workspace"),
        ("validate", "make engine-test ARGS=\"-p modv-app --lib"),
        ("validate-renderers", "make test-renderers-shard"),
        ("validate-e2e", "make test-e2e-vmodv"),
    ] {
        let block = job_block(&release, job);
        let clean = block
            .find("make coverage-clean")
            .unwrap_or_else(|| panic!("`{job}` must clean stale coverage artifacts once"));
        let first = block
            .find(first_suite)
            .unwrap_or_else(|| panic!("`{job}` must run `{first_suite}`"));
        assert!(
            clean < first,
            "`{job}` must clean coverage artifacts before its first suite"
        );
    }
    let merged = job_block(&release, "coverage");
    let merge = merged
        .find("make coverage-merge")
        .expect("release coverage must merge all four profiles");
    let canary = merged
        .find("make coverage-summary")
        .expect("release coverage must verify retained unit-test coverage");
    assert!(
        merge < canary,
        "the release canary must inspect the merged LCOV report"
    );
}

#[test]
fn dockerfile_provides_lcov_tools_for_the_merge() {
    let dockerfile = read_text(&repo_root().join("Dockerfile"));
    assert!(
        rust_stage(&dockerfile).contains(" lcov"),
        "the `rust` image must install lcov/genhtml so the merged HTML report \
         can be built in CI"
    );
}
