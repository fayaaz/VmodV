# Default Scenes and migrations

Default Scenes are versioned seed data, not a release changelog. The current
definitions live in `crates/modv-engine/data/default-scenes.json`; the native
app and the browser shell both seed from that data.

## Sources of truth

| Path | Responsibility |
| --- | --- |
| `crates/modv-engine/data/default-scenes.json` | Scene names, introduced version, timing, Groups, module props and input links. |
| `crates/modv-engine/src/default_scenes.rs` | `DEFAULTS_VERSION`, seeding, retired names and in-place refresh rules. |
| `crates/modv-engine/src/default_scene_migrations.rs` | Version-keyed renames/removals and the id-aware migration helpers. |
| `crates/modv-engine/src/default_scenes*.rs` | Inline unit tests for seeding, refresh and migration behaviour. |
| `crates/modv-app/tests/` | Manifest, static-guard and real-app regression coverage. |

`DEFAULTS_VERSION` is independent of the application/release version. A
release tag comes from Conventional Commits; routine defaults overhauls ship
as `feat(scenes):` changes and do not imply a breaking release.

## Upgrade semantics

- New default Scenes are appended when their names are neither already seeded
  nor already present.
- A renamed or retired seeded Scene needs a version-keyed migration. Merely
  changing the seed data would leave the old Scene in an existing library.
- An edited definition can be refreshed in place for installs on the previous
  defaults version. This is how changes reach a library that already stores the
  Scene's name and id.
- Only Scenes recorded as seeded are migrated. User-created Scenes, including
  same-named user Scenes, are preserved. With persisted seed ids, a migration
  follows the seeded Scene even if the user renamed it.
- Rename collisions and ambiguous legacy name-only state are skipped rather
  than overwritten. Re-running an applied migration is inert.

When changing the defaults, update the data and the appropriate seed, refresh
or migration table in the same change. Add a regression test before changing
the implementation, then exercise the edited Scenes in a built AppImage as well
as running the unit/e2e suites.

## Composition rules

The historical preset review established rules that still apply when adding or
editing defaults:

- A Scene does not need a Background, Foreground and Effects Layer. Sparse
  Scenes with one Layer, or with intentionally empty Layers, are valid.
- Scene documents store nested `layers: [{ groups: [...] }]`; the defaults data
  still authors flat Groups and the seeder wraps each Group in its own Layer,
  so the shipped visuals are unchanged.
- Keep an emptied row when its position/timing is meaningful; do not add a
  filler module just to make the grid look uniform.
- Gallery category and Layer placement are related but not identical. A 2D shape
  is not an effect merely because it is visually subtle, and an effect may be
  chained after a generator inside a Foreground row.
- Prefer one deliberate effect chain over redundant filters. Avoid defaults
  that are busy, twitchy or strobe-heavy without a musical reason.
- Audio links and tweens should smooth the visual response. Beat-synced effects
  need restrained alpha/period values rather than hard full-frame flashes.
- Deliberately background-free Point10 visuals must composite over lower rows.
  Water Ripple, Attractor Particles and the Chromatic Line/Wave variants follow
  this rule; full-frame artwork such as Square Tunnel, Light Tunnel and The Cave
  can remain opaque. Plane9 Wormhole and Plane9 Boxy clear to opaque black, so
  they always sit on their own solid backdrop.
- Do not use webcams in seeded defaults. Users choose their own capture devices.

## Historical defaults batches

These notes preserve the intent behind the migration data; they are not a list
of the currently shipped Scenes. Some names below were retired or renamed by
later batches.

| Defaults version | Historical change |
| --- | --- |
| 7 | Added Circular Mountain, built from `fractal-mountain-tunnel` with the Circular Screen / Corner Color Tint / badtv chain and audio links. |
| 8 | Retired Ferrofluid Pulse, Kaleidoscope Cathedral, Slit Scan Horizon, Spiral Particles, Spectral Bloom, Fractured Kaleidoscope and Broken Mirror Ball. Renamed Chromatic Sphere → Chromatic Waveform, VHS Afterglow → Digital Black Hole, It Comes At Night → It Twirls At Night, Neon Grid → Smoke Tunnel and Twirl Tunnel → Golden Spiral Tunnel. Added Rave.exe. |
| 9 | Simplified redundant effect chains and duplicate foregrounds; introduced sparse one-Layer Scenes and effects chained inside Foreground Layers. Removed Twirl except from It Twirls At Night, removed RGB Halftone from preset effects, restrained/synced Strobe, and removed plain Waveform/Point10 Waveform/Bar while preserving empty Layers. Kept Mesmer out of Effects Layers. |
| 10 | Added Earth and Sun; categorised Bands as a 2D Scene; removed Radial Replicate from presets; moved RGB Shift/Digital Glitch into effect chains; retired Roto Zoom Riot. |
| 11 | Re-ran the in-place refresh for libraries already saved at version 10, preserving custom Scenes and row names. |
| 12 | Removed Bands from all presets and removed its module-scoped links, leaving cells empty where necessary. Version-11 libraries were rebuilt in place with the same ids/names. |
| 13–current | Later batches are documented beside `DEFAULTS_VERSION` and the migration table. They include filter/module retirements, transparent Point10 Layer placement, version-keyed removals, the heavy volumetric Point10 defaults retirement, and new sparse Scenes built around previously unused modules. |

Related Point10 control work from the same review is preserved in the generated
module catalogue: Smoke Room/DVD Room's `boxXYScale` changes the glass room and
simulation grid without scaling the orb, while Ball of Fire/Rolling Fire's
`sceneOffsetX`/`sceneOffsetY` pan the camera and look-at target together.

For the exact revision history, use the data file's `introducedVersion` values,
the comments in `default_scenes.rs`, and `git log --follow -- crates/modv-engine/data/default-scenes.json`.
