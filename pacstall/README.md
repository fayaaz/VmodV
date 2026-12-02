# VmodV pacstall repository

This directory is a [pacstall](https://pacstall.dev) repository. Pacstall reads
`packagelist` from the repository root and downloads each recipe from
`packages/<name>/<name>.pacscript`.

## Install

```bash
sudo pacstall -A https://github.com/fayaaz/VmodV/tree/main/pacstall
sudo pacstall -I vmodv
```

The `/tree/main/...` form is required: pacstall assumes the `master` branch for
a bare GitHub URL, and these files live on `main` inside this subdirectory.

Upgrade and remove:

```bash
sudo pacstall -Up
sudo pacstall -R vmodv
```

## Layout

| Path | Purpose |
| --- | --- |
| `packagelist` | Package names pacstall can install from this repository. |
| `packages/vmodv/vmodv.pacscript` | Pinned recipe for the current release. |

On **amd64** the recipe uses the release `.deb` (`VmodV-<version>-amd64-ubuntu24.04.deb`):
pacstall downloads it, apt resolves the upstream dependency list, and the
package's own desktop entry and icon are installed. The release has no arm64
`.deb`, so on **arm64** the recipe extracts the release AppImage under
`/opt/vmodv` and adds `/usr/bin/modv` (plus the `vmodv` compat symlink), the
desktop entry and the icon. That AppImage bundles GStreamer and its plugin
closure, so the host only needs Vulkan and the usual desktop libraries.

## Updating after a release

`pkgver` and the two checksums are the only version literals in the tree.
Regenerate the recipe from the published release assets and commit the result:

```bash
tools/pacstall-bump.sh                    # latest GitHub release
tools/pacstall-bump.sh --version 2.51.1   # explicit release
tools/pacstall-bump.sh --check            # CI-style freshness check
```

The tool downloads `VmodV-<version>-amd64-ubuntu24.04.deb` and
`VmodV-<version>-aarch64.AppImage`, hashes them and rewrites the recipe. Use
`--asset-dir DIR` to hash already-downloaded copies, or `--stdout` to print the
recipe without writing it.

The guard test in
[`crates/modv-app/tests/pacstall_repo.rs`](../crates/modv-app/tests/pacstall_repo.rs)
checks the repository layout, the release URLs and that the committed recipe is
the bump tool's output.
