# syntax=docker/dockerfile:1
#
# Rust-only build for VmodV. The app and installers contain no Node, Yarn or
# Electron runtime: the app is the `modv` binary in the `crates/` workspace, and
# the VmodV installers bundle that binary plus ISF and Point10 resources. The
# wasm toolchain copies Node solely to execute `wasm-bindgen-test`; it is never
# part of a packaged app.
#
# Targets:
#   rust             clang/fmt, GStreamer/PipeWire/Vulkan/Xvfb toolchain used by
#                    `make engine*`, `make dev` and `make test-e2e-vmodv`.
#   vmodv-build      shared workspace copy for the two installer stages.
#   vmodv-appimage   builds the AppImage into its cache-mounted target; this is
#                    the stage `make appimage` exports with `--output type=local`.
#   vmodv-deb        builds the .deb (used by `make docker-package`).
#   appimage / deb   metadata-only stages holding the respective artifact.
#   artifacts        both installers, for `docker buildx --output type=local`.

ARG DEBIAN_RELEASE=trixie
# The release workflow's Ubuntu .deb matrix overrides BASE_IMAGE with
# --build-arg; the default build stays on Debian trixie.
ARG BASE_IMAGE=debian:${DEBIAN_RELEASE}-slim

FROM ${BASE_IMAGE} AS base
# BuildKit cache mounts keep local `docker buildx` rebuilds warm after a
# Dockerfile edit. Scope the apt caches by base image: a Debian index/archive
# cache must never be reused by an Ubuntu leg with different package versions.
# The lists are not deleted at the end of the RUN (that would empty the cache
# mount); they live only in the cache, never in the image layer.
ARG BASE_IMAGE
ENV DEBIAN_FRONTEND=noninteractive
RUN --mount=type=cache,id=apt-archives-${BASE_IMAGE},target=/var/cache/apt,sharing=locked \
    --mount=type=cache,id=apt-lists-${BASE_IMAGE},target=/var/lib/apt/lists,sharing=locked \
    rm -f /etc/apt/apt.conf.d/docker-clean \
    && apt-get update \
    && apt-get install -y --no-install-recommends \
      ca-certificates \
      curl \
      wget \
      git \
      make \
      g++ \
      pkg-config \
      file \
      fakeroot \
      dpkg \
      binutils \
      xz-utils \
      zstd \
      libarchive-tools
WORKDIR /app

# The day-to-day toolchain for every `make engine*` / `make vmodv*` target.
# The runtime packages are also what the Xvfb-backed VmodV e2e harness and the
# packaged-app smoke checks need, so one image serves build, test and package.
FROM base AS rust
ARG BASE_IMAGE
RUN --mount=type=cache,id=apt-archives-${BASE_IMAGE},target=/var/cache/apt,sharing=locked \
    --mount=type=cache,id=apt-lists-${BASE_IMAGE},target=/var/lib/apt/lists,sharing=locked \
    rm -f /etc/apt/apt.conf.d/docker-clean \
    && apt-get update \
    && apt-get install -y --no-install-recommends \
      libvulkan-dev \
      mesa-vulkan-drivers \
      libasound2-dev \
      libudev-dev \
      libpipewire-0.3-dev \
      libpipewire-0.3-0 \
      libgstreamer1.0-dev \
      libgstreamer-plugins-base1.0-dev \
      gstreamer1.0-plugins-base \
      gstreamer1.0-plugins-good \
      gstreamer1.0-plugins-bad \
      gstreamer1.0-libav \
      gstreamer1.0-pipewire \
      patchelf \
      pax-utils \
      libclang-dev \
      libxkbcommon-dev \
      libxkbcommon-x11-0 \
      libgl1-mesa-dev \
      libwayland-dev \
      libx11-dev \
      libx11-6 \
      libxcursor1 \
      libxrandr2 \
      libxi6 \
      libxinerama1 \
      libxcb-render0 \
      libxcb-shape0 \
      libxcb-xfixes0 \
      libxcb-xkb1 \
      xvfb \
      xauth \
      lcov
ENV RUSTUP_HOME=/usr/local/rustup \
    CARGO_HOME=/usr/local/cargo \
    PATH=/usr/local/cargo/bin:$PATH
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs \
      | sh -s -- -y --default-toolchain stable --profile minimal --no-modify-path \
    && rustup component add rustfmt clippy llvm-tools-preview \
    && cargo install cargo-llvm-cov --locked --version 0.9.2

FROM node:24-slim AS node

# WebAssembly toolchain for the GitHub Pages module catalogue's live
# previews and the browser shell. Separate from `rust` so the normal app
# build/test image stays lean; `make preview-wasm` builds this stage. Node is
# test-only here: `wasm-bindgen-test-runner` needs it to execute wasm unit tests.
FROM rust AS wasm
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    rustup target add wasm32-unknown-unknown \
    && cargo install wasm-bindgen-cli --version 0.2.130 --locked
COPY --from=node /usr/local/bin/node /usr/local/bin/node

# Shared workspace copy for the two installer stages. Keeping the `COPY` here
# means `make appimage` and `make docker-package` reuse one context layer; both
# installer stages compile into the same cache-mounted target directory.
FROM rust AS vmodv-build
ARG BASE_IMAGE
# No version literal lives in the tree; the host passes the git-tag-derived
# version via `docker buildx build --build-arg VMODV_VERSION=...` (make
# appimage does this via tools/version.sh). The fallback only marks a build
# made without the argument. .git is not in the context.
ARG VMODV_VERSION=0.0.0-dev
ENV APP_VERSION=${VMODV_VERSION} \
    CARGO_TARGET_DIR=/app/crates/target
COPY . .

# The AppImage stage. The cache mounts make repeat builds incremental even
# though `COPY . .` invalidates the layer above: the registry survives, and only
# changed crates recompile. Scope the target cache by base image so an Ubuntu
# leg never reuses trixie objects.
FROM vmodv-build AS vmodv-appimage
ARG BASE_IMAGE
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,id=cargo-target-${BASE_IMAGE},target=/app/crates/target \
    bash tools/vmodv-appimage.sh

# The .deb stage, used by `make docker-package`. DEB_ARCH is the Debian
# architecture token (amd64/arm64); DEB_SUFFIX names the per-Ubuntu release
# artifacts. Both default empty: the script detects the native architecture and
# writes the unsuffixed package.
FROM vmodv-build AS vmodv-deb
ARG BASE_IMAGE
ARG DEB_ARCH=
ARG DEB_SUFFIX=
ENV DEB_ARCH=${DEB_ARCH} \
    DEB_SUFFIX=${DEB_SUFFIX}
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,id=cargo-target-${BASE_IMAGE},target=/app/crates/target \
    bash tools/vmodv-deb.sh

FROM scratch AS appimage
COPY --from=vmodv-appimage /app/dist/*.AppImage /

FROM scratch AS deb
COPY --from=vmodv-deb /app/dist/*.deb /

FROM scratch AS artifacts
COPY --from=appimage / /
COPY --from=deb / /
