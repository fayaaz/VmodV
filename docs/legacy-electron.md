# Legacy Electron archive

The Electron/Vue implementation was removed from the working tree in the
VmodV 2.0 cleanup. It is preserved locally and in the repository history:

| Ref | Points at |
| --- | --- |
| branch `legacy-electron` | commit `6c74947e`, the complete pre-cleanup Electron tree |
| tag `v1.x-final` | the same commit (`6c74947e`) |
| commit `4a2a4164` | this branch's HEAD before the deletion commits (includes the final asset relocation) |

Do not delete or move those refs; they are the only supported way to retrieve
the old application, its Playwright/Vitest suites and its packaging pipeline.

## Retrieve a copy

Read a file without checking the branch out:

```bash
git show legacy-electron:package.json
git show legacy-electron:src/renderer/src/application/worker/index.worker.js
```

Create a worktree for a local build or investigation:

```bash
git worktree add ../modV-legacy-electron legacy-electron
cd ../modV-legacy-electron
```

The archived tree needs its original toolchain (Docker with the Node/Yarn
image, `make install`, `make dev`). None of that tooling exists in this tree,
and the Electron app is no longer maintained or released.

## Historical development record

The former root task checklist mixed completed 1.x feature work with the
short-lived Rust hybrid experiment. It was retired rather than maintained as a
second changelog. This section preserves the architectural context; current
behaviour is documented in `AGENTS.md`, `README.md` and the subsystem notes.

### Completed 1.x work

- **Media and persistence:** camera resolution/FPS selection, camera index
  selection, disconnect/reconnect recovery, remembered camera/audio inputs and
  ordering, lazy screen-picker creation, native PipeWire loopback capture, and
  remembered main/output-window display, bounds and maximised/fullscreen state.
- **Audio:** bass/mid/treble input links, automatic BPM detection, improved
  high-BPM beat detection, and a treble band beginning at 2 kHz.
- **Scenes and Performance:** explicit Scene Apply instead of apply-on-click,
  independent per-cell dwell timing, phrase-aware scheduling, transition
  allowlists for manual changes, crossfades for automatic cell changes,
  prewarming heavy Point10 Scenes, and keeping a fading Background/Foreground
  visible to the rows that inherit it.
- **Modules and defaults:** Point10 imports and native ports, module/scene
  retirements, transparent compositing for background-free visuals, Gallery
  categories, and the default-Scene composition/migration rules now collected
  in [default-scenes.md](./default-scenes.md).
- **Application/build lifecycle:** clean shutdown without orphaned process
  trees and Docker/make builds without a host npm/Yarn dependency.

Exact commit references remain available through
`git log --all --follow -- CHANGES.md`. The archived branch also carries its
copy of the checklist and the original Vitest/Playwright suites.

### Rust hybrid engine (superseded)

Before the Rust-only cleanup, an opt-in `MODV_ENGINE=1` path ran a Rust engine
beside the Electron UI. It was an intermediate architecture, not a supported
configuration of current VmodV.

| Stage | Delivered |
| --- | --- |
| M0/M1 spike | Native winit/wgpu Vulkan presentation on Wayland; Electron supervision with heartbeat, restart budget and snapshot restore; shared-memory preview channel; Point10 Chromatic Line port. |
| M2/M3 | Engine state and preset round-trip, canvas-semantics render graph, built-in WGSL shaders, ISF parser/GLSL→WGSL translator, wgpu 2D facade and packaged engine integration. |
| M4–M6 progress | Engine-owned Scenes, playlists and persistence; Point10 audio/particle/postfx infrastructure and initial scenes; Meyda/BeatDetektor/MIDI-clock analysis plus OSC/MIDI/NDI transports. |
| M4–M7 | All 25 hybrid Point10 scenes and the ISF corpus, real music reaction, Input Link evaluation, BPM tweens, Gallery/Scene hover previews, six shader transitions with Fade fallback, and default-Scene migrations. |
| Hardening review | ISF trailing-implicit passes, PipeWire format negotiation, cold-start sync, tween/playhead integrity, preview IPC/ring memory safety, preview-instance lifetime, restore bookkeeping, capture bounds, socket permissions/unlink safety, 2D clipping/self-sampling, mip alignment, Point10 audio parity and ISF override embedding. Unsupported hybrid-only UI features were disabled visibly instead of silently no-oping. |

Camera, screen and file/video capture remained renderer-side, which kept the
hybrid opt-in. Reported checkpoints included live 160 BPM radio driving a linked
prop and a 5,885 fps headless run, 1,630 Rust plus 1,005 Vitest tests after
hardening, and 144 real-binary e2e checks at the M4–M7 verification; those are
historical figures, not current suite totals.

The hybrid was superseded by the current single-process `modv` binary. The
full design, spike measurements, progress reports and review are retrievable
from the archive, for example:

```bash
git show legacy-electron:docs/rust-hybrid.md
git show legacy-electron:docs/rust-hybrid-spike.md
git show legacy-electron:docs/rust-hybrid-progress.md
git show legacy-electron:docs/rust-hybrid-review.md
```

The archived Electron supervisor tests mentioned in
[vmodv-e2e.md](./vmodv-e2e.md) also live only in that archive; the current
single-process recovery tests replace their intent.

## What stays in this tree

`resources/isf`, `resources/point10/textures`, the VmodV installer assets and
the Rust ports of the Electron behaviour remain current. The legacy archive is
for reference only; fixes and features land in `crates/`.
