# TEST_REVIEW.md follow-up

Changes made while working through the review, plus the similar problems and
bugs I found but did **not** change. Read this alongside `TEST_REVIEW.md`.

---

## Fixed / improved

### Tautological or no-op tests
- `modv-engine::scene_timing::resolve_scene_timing_matches_normalize` now
  asserts concrete seconds **and** the bar-unit conversion instead of comparing
  the alias with the function it calls.
- `modv-app::compositor::milkdrop_texture_id_...` now pins
  `"milkdrop:module-a"` (and keeps the cross-type `assert_ne!`s).
- `modv-app::scene_transition::uniform_block_is_sixteen_bytes` now compares the
  whole 16-byte array to the expected byte layout instead of `len() == 16`.
- `modv-ui::theme` renamed the contradictory
  `semantic_colours_stay_outside_the_green_ladder` (`OK == ACCENT` by design) to
  `success_aliases_the_accent_while_other_semantics_stay_distinct` and added the
  missing `DANGER != WARNING` check.
- `modv-ipc::message::event_state_delta_roundtrip` now asserts the **decoded**
  event name/data rather than the input object.
- `modv-renderers::shader::modules::module_count_is_33` no longer restates the
  `MODULE_COUNT` constant; it checks the registry.
- `modv-render::blend`: `expected.dedup()` no-op removed; renamed
  `normal_and_source_over_..._same_names_behaviour`.
- Removed the duplicated `meyda::rms` assertion line.
- `modv-app::vmodv` removed `gallery_module_previews_start_in_performance_mode`:
  `preview_ready` has no performance-mode input, so it could never test its
  claim (it duplicated `previews_wait_for_the_interval`). The surviving test's
  comment records that `answer_preview_requests` deliberately has no veto.
- `modv-media::bands::exposes_the_raw_signal...` now asserts
  `raw == clamp(internal / gain)` for bands/lanes/cells instead of array lengths
  that are compile-time constants.
- `modv-app::renderer` compile-only `chromatic_line` test now checks the
  re-exported types are the canonical ones via `TypeId` (and still type-checks).

### No-assert / weak tests strengthened
- `modv-ui/tests/p0_widgets::range_control_renders_and_exposes_its_label` now
  queries the `gain` label and the `E`/`T` badges. `theme::badge` now registers
  accessibility info so the badges are queryable (also an a11y improvement).
- `modv-app` live audio smoke tests assert `sample_rate > 0` and finite bands
  when a device/server is available. They still skip loudly when there is none.
- `modv-app::module_registry::every_registered_scene_constructs` now checks the
  constructed scene's `name()` matches the definition, not just `is_some()`.
- `modv-app::midi::stop_clears...` now checks all four things `stop()` clears
  (connections, devices, clock, learn arm).
- `modv-app::performance::performance_row_changes_always_fade...` now asserts
  the fade duration, target alpha, in-flight state and ghost Group.
- `modv-render::graph_tests::frame_graph_module_slots_compile_and_noop` now
  reads back the target and asserts it is unchanged (a real no-op check).
- `modv-render` error tests now match `GraphError::{MissingTexture,
  MissingUsage}` and the new tests assert `Display` text.
- `modv-render::frame_graph` added pure tests for `row_fade_alphas`
  (endpoints/smoothstep/clamps/NaN/∞) and `clamp_unit`.
- `modv-ui::range_control` added cases for zero/reversed spans, non-finite input,
  empty/unit-only text, unchanged commits, cancel, and formatting tiers.
- `modv-ui` added a combined `apply_loop_edit` branch test and
  `applySceneRow`/`applyScene`/`clearSceneCell` action payload tests.
- `modv-app::compositor` added `isf_values` coverage (all input types, skipped
  wrong shapes, `isf_int`, JS truthiness) — previously untested.
- `modv-preview-wasm` added `isf_uniform_bytes` field/offset/out-of-range tests,
  `timeDelta` tests, and `prop_bytes` bool/array/unknown-default tests.
- `modv-web::scenes` gained **16** tests: an empty library, add/rename/move/
  remove, timing round-trip and clamping, enabled/timing, cell disabling and
  pruning, row count, unit conversion, current Scene/toggles, JSON round-trip,
  invalid documents, and invalid performance values. This module previously had
  **zero** tests.

### Naming / stale comments
- `default_scenes::ships_at_least_54...` → `ships_at_least_51...` (body always
  asserted `>= 51`).
- `vmodv::hover_previews_render_at_thumbnail_resolution` →
  `preview_constants_fit_the_thumbnail_budget` (it checks constants).
- `pipewire::sources_enumeration_...` → explicitly says `_source_contract_`.
- `modv-render::blend` `JS_TOKENS`/provenance comment corrected: the list is the
  29 canvas tokens (15 CSS blend + 13 Porter-Duff + appended `screen`), not a
  nonexistent JS file with 28 entries. `unknown_tokens_are_rejected` is now
  `screen_is_a_valid_token_and_unknown_tokens_are_rejected` and asserts
  `screen` maps instead of contradicting itself. The WGSL header says 29.
- `modv-render::graph_tests` error tests no longer use `Display` substrings for
  variants that carry structured data.

## Bugs found and fixed

1. **`modv-web::scenes::SceneLibrary::set_timing` did not clamp.** The desktop
   `Store` runs `normalize_scene_timing_values`, so a UI request of `0/0` became
   `1/2` seconds there but stayed `0/0` in the browser. `set_timing` now uses the
   same normalisation; `set_timing_clamps_like_the_desktop_engine` covers zero,
   inverted and non-finite values. (Found while adding the missing tests.)
2. **`modv-preview-wasm` wrote the absolute clock into the ISF `timeDelta`
   source.** Native ISF tracks a per-frame delta; the preview wrote `self.time`,
   so any previewed shader using `timeDelta` animated at the wrong rate. Added a
   `time_delta` field (tick-driven, 0 on seek, non-finite ticks ignored) and a
   regression test.
3. **Stale/contradictory blend docs and naming** (see above) — not a runtime
   bug, but the test name asserted the opposite of the implementation and the
   shader comment claimed 28 modes while 29 are supported.
4. **Three copies of `civil_from_days`** (`compositor`, `window`, `logging`)
   are now one `modv-app::civil` module with known-date and weekday tests. This
   removes the window/logging copies that had no direct coverage.
5. **`StartHueRng::next_hue` could duplicate a start hue.** After seven random
   retries it fell back to the last used hue, so `AttractorParticles` could
   load two lava balls in the same colour (caught by the Release workflow's
   renderer job). The fallback now scans the ROYGBIV pool for a free hue, and
   `every_seed_picks_five_visibly_distinct_start_hues` scans 10,000 seeds.
6. **The parity manifest referenced the old `ships_at_least_54...` test name**
   after the rename; `tests/e2e-rust/parity.json` now points at
   `ships_at_least_51...` (caught by the Release e2e job).

## Similar problems / residual risks for you to review

- **Point10 source-contract cluster is untouched.** ~400 `compact_contains` /
  `shader_keeps_*` / six `*_fidelity_red_contract` tests still pin spelling and
  formatting across `.rs`/`.wgsl`/other crates. Converting them needs the
  golden-frame helper; I did not start that.
- **Silent skips remain.** GPU (`try_engine`), GStreamer, OSC, PipeWire, NDI and
  the audio live-smoke tests still return `Ok` without running. The live tests
  now assert *when* hardware is present, but there is still no skip count or
  CI canary, and no `#[ignore]`. `modv-media`'s PipeWire `sources()` still has
  only a source-text contract plus a silently-skipping smoke test.
- **`modv-app/tests` static guards are unchanged** — they remain intentional
  CI/packaging contracts, not runtime tests.
- **`modv-preview-wasm`/`modv-web` wasm-only modules** (`app`, `mic`, `storage`,
  `PreviewEngine`) still have no `wasm-bindgen-test` runner.
- **`modv-engine::default_scenes`** still asserts `len() >= 51` (now honestly
  named); the exact current roster (56 names) is not pinned. Add an exact-roster
  guard only if you want default-Scene changes to require a test update.
- **`modv-app::performance::phrase_flip_at_or_after_the_maximum_window...`**
  still does not isolate the phrase path from the dwell deadline; it needs a
  fixture where dwell is comfortably below the maximum.
- **`modv-web::SceneLibrary::set_cell_enabled`** accepts row indexes beyond the
  Scene's current groups; `disabled_cells()` then hides them until a row exists.
  That appears intentional (JSON round-trips), but worth a product decision.
- **`modv-app::store_ops::osc_create_server_defaults_to_loopback`** and the
  `render_scale` clamp test still silently return/skip when the host/GPU is
  absent; the pure scale clamp is covered separately by `RenderSettings`.
- **`modv-ui::scene_grid_monitor`** golden still cannot verify dimming (its own
  comment says the pure test covers it); the golden remains a shape check.
- **`modv-app::scene_transition` `applySceneRow`** payload construction still
  looks only partially covered; the UI action builder is now tested, but the
  engine arm is not.
- **Duplicate/alias constant assertions** (`OK == ACCENT`, `DOCK_FILL ==
  STRIP_FILL`, `MODULE_COUNT`) are mostly gone or renamed, but a few palette/
  roster alias assertions remain deliberately as visual/roster intent guards.

## Verification

Run in this worktree:

- `make engine-test ARGS="-p modv-engine -p modv-render -p modv-ipc -p modv-media --lib"` — 928 passed.
- `make engine-test ARGS="-p modv-ui -p modv-web -p modv-preview-wasm --lib"` — 350 passed.
- `make engine-test ARGS="-p modv-ui --test p0_widgets"` — 5 passed.
- `make engine-test ARGS="-p modv-renderers --lib"` — 1136 passed, 2 ignored.
- `make engine-test ARGS="-p modv-app --lib"` — 885 passed.
- `make engine-test ARGS="-p modv-app --test e2e_manifest"` — passed.
- `make test-e2e-vmodv` — all ten real-binary suites passed.
- `make engine-lint` — clippy `-D warnings` + `rustfmt --check` clean.
- `make test-static-guards` — all guards passed.
- `make web-check` — wasm32 compile gate passed.
- `make build` — refreshed `dist/VmodV-2.48.1-x86_64.AppImage` and
  `dist/VmodV-2.48.1-amd64.deb` after the changes.
