#!/usr/bin/env bash
# Nightly retry of capacity-starved Release runs for the latest release.
#
# `release.yml` builds each artifact in its own job. A runner that never
# acquires capacity (the macOS arm64 runner is the usual case) leaves that job
# `cancelled` with no executed steps: the release and every other platform's
# assets still publish, but the starved artifact is missing. This script finds
# the Release workflow run behind the **latest published release** and, only
# when every unsuccessful job is that capacity shape, re-runs the failed jobs
# (`gh run rerun --failed`). GitHub re-runs their dependent attach jobs too, so
# a later attempt can attach the missing artifact.
#
# It never touches an older release's run and never retries a run with a real
# test/build failure (a job that ran steps and failed).
#
# Test seam: RELEASE_TAG/RELEASE_SHA override the gh lookups,
# RUNS_TSV_FILE/JOBS_TSV_FILE supply pre-projected rows, DRY_RUN=true only
# reports.
set -euo pipefail

REPO="${GITHUB_REPOSITORY:-${GH_REPO:-}}"
DRY_RUN="${DRY_RUN:-false}"

fail() {
    printf 'retry-capacity-runs: %s\n' "$*" >&2
    exit 1
}

[ -n "$REPO" ] || fail 'GITHUB_REPOSITORY is not set'

TAG="${RELEASE_TAG:-}"
if [ -z "$TAG" ]; then
    # The latest non-draft, non-prerelease release.
    TAG=$(gh api "repos/${REPO}/releases/latest" --jq '.tag_name' 2>/dev/null || true)
fi
if [ -z "$TAG" ]; then
    printf 'no published release yet; nothing to retry\n'
    exit 0
fi

SHA="${RELEASE_SHA:-}"
if [ -z "$SHA" ]; then
    SHA=$(gh api "repos/${REPO}/commits/${TAG}" --jq '.sha')
fi

# One row per Release run: id, head sha, status, conclusion, attempt.
if [ -n "${RUNS_TSV_FILE:-}" ]; then
    runs=$(cat "$RUNS_TSV_FILE")
else
    runs=$(gh api \
        "repos/${REPO}/actions/workflows/release.yml/runs?branch=main&per_page=100" \
        --jq '
            .workflow_runs[]
            | [.id, .head_sha, .status, (.conclusion // ""), (.run_attempt | tostring)]
            | @tsv
        ')
fi

# The newest run for the release's commit.
run_id=''
run_status=''
run_conclusion=''
while IFS=$'\t' read -r id head_sha status conclusion attempt; do
    [ -n "$id" ] || continue
    if [ "$head_sha" = "$SHA" ]; then
        run_id="$id"
        run_status="$status"
        run_conclusion="$conclusion"
        break
    fi
done <<< "$runs"

if [ -z "$run_id" ]; then
    printf 'no Release run for %s; nothing to retry\n' "$TAG"
    exit 0
fi
if [ "$run_status" != 'completed' ] || [ "$run_conclusion" != 'failure' ]; then
    printf 'Release run %s for %s is %s/%s; nothing to retry\n' \
        "$run_id" "$TAG" "$run_status" "$run_conclusion"
    exit 0
fi

# One row per job: run id, conclusion, step count, runner name.
if [ -n "${JOBS_TSV_FILE:-}" ]; then
    jobs=$(cat "$JOBS_TSV_FILE")
else
    jobs=$(gh api --paginate "repos/${REPO}/actions/runs/${run_id}/jobs" --jq '
        .jobs[]
        | [.run_id, (.conclusion // ""), (.steps | length), (.runner_name // "")]
        | @tsv
    ')
fi

# A capacity failure is a cancelled/timed-out job that never executed a step.
# Anything else (a failed step, a job cancelled mid-build, a job still running)
# blocks the retry: this must not paper over a real failure.
unstarted=0
blocked=0
while IFS=$'\t' read -r job_run conclusion steps runner; do
    [ "$job_run" = "$run_id" ] || continue
    case "$conclusion" in
        success | skipped | neutral) continue ;;
        cancelled | timed_out)
            if [ "${steps:-0}" -eq 0 ]; then
                unstarted=$((unstarted + 1))
            else
                blocked=$((blocked + 1))
            fi
            ;;
        *) blocked=$((blocked + 1)) ;;
    esac
done <<< "$jobs"

if [ "$blocked" -gt 0 ] || [ "$unstarted" -eq 0 ]; then
    printf 'Release run %s for %s has no capacity-only failure; not retrying\n' \
        "$run_id" "$TAG"
    exit 0
fi

if [ "$DRY_RUN" = 'true' ]; then
    printf 'would rerun %s (capacity) for %s\n' "$run_id" "$TAG"
else
    gh run rerun "$run_id" --failed --repo "$REPO"
    printf 'rerunning %s (capacity) for %s\n' "$run_id" "$TAG"
fi
