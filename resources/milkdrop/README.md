# Bundled MilkDrop presets

The only MilkDrop preset corpus VmodV redistributes. The files ship read-only
in the installers as `usr/share/vmodv/milkdrop/` (the AppImage stages them the
same way; the portable ZIP/app bundles put them beside `isf/` and `textures/`)
and are registered as modules at startup.

## Provenance

- Upstream: [M0Rf30/projectm-presets](https://github.com/M0Rf30/projectm-presets)
  (`modern/` selection), imported from
  [howels/milk-ddp](https://github.com/howels/milk-ddp) `presets/modern/`.
- Author: Gianluca Boiano (M0Rf30).
- Licence: **MIT** — see [LICENSE](LICENSE). The copyright and permission
  notice must travel with these files in any redistributed build.

## What is here

| File | Notes |
| --- | --- |
| `M0Rf30 - Aurora Cathedral.milk` | aurora over a fjord; warp + comp shaders |
| `M0Rf30 - Bioluminescent Abyss.milk` | volumetric-looking glow field |
| `M0Rf30 - Fractal Sanctum.milk` | Julia-set stained glass |
| `M0Rf30 - Hyperspace.milk` | radial warp tunnel |
| `M0Rf30 - Kali Nebula Flythrough.milk` | raymarched kaleidoscopic nebula |
| `M0Rf30 - Liquid Chrome Kaleidoscope.milk` | chrome shader ball |
| `M0Rf30 - Nebula Forge.milk` | nebula flythrough |
| `M0Rf30 - Neon Sacred Geometry.milk` | neon geometry |
| `LICENSE` | upstream MIT licence text |

`M0Rf30 - Tramonto sul Golfo.milk` is deliberately **excluded**: it samples
MilkDrop's volumetric noise samplers (`sampler_noisevol_lq/hq`), which this
runtime does not implement, so it would register as a tile that draws nothing.

## Adding to this folder

Every file here ships to users, so it must be permissively licensed and
recorded in `THIRD_PARTY_NOTICES.md` (the `bundled_milkdrop_corpus_is_mit_and_attributed`
guard enforces the attribution, and `crates/modv-renderers/tests/bundled_milkdrop_presets.rs`
fails the build when a preset does not compile). Do not add GPL, NC or
NC-SA presets: they cannot be redistributed with an MIT build.
