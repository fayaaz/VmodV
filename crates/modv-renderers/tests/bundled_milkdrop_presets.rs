//! The bundled MilkDrop corpus must actually render on our runtime.
//!
//! `resources/milkdrop` ships in the AppImage and the `.deb` (as
//! `usr/share/vmodv/milkdrop`) and is registered as read-only preset modules at
//! startup, so every file in it is a promise to users: it must parse, its EEL
//! equations must compile, and both shader stages must survive the HLSL → GLSL
//! → naga → WGSL path. A preset that fails here would show up in the Gallery as
//! a tile that silently draws nothing, because the compositor skips a preset
//! whose compilation failed for the rest of the session.
//!
//! The corpus is [M0Rf30/projectm-presets](https://github.com/M0Rf30/projectm-presets)
//! (MIT); its licence text travels with the files. See
//! `THIRD_PARTY_NOTICES.md` and `docs/milkdrop-presets.md`.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use modv_renderers::milkdrop::{
    MilkFailureCache, compile_preset, meta_from_document, parse_milk, synthesise_props,
};

/// `<repo>/resources/milkdrop`, resolved from this crate's manifest directory.
fn corpus_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../resources/milkdrop")
        .canonicalize()
        .expect("the bundled MilkDrop corpus resolves")
}

/// Every `*.milk` preset in the corpus, sorted by path.
fn bundled_presets() -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut pending = vec![corpus_dir()];
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(&dir).expect("the corpus directory is readable") {
            let path = entry.expect("a readable corpus entry").path();
            if path.is_dir() {
                pending.push(path);
            } else if path
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("milk"))
            {
                found.push(path);
            }
        }
    }
    found.sort();
    found
}

#[test]
fn the_bundled_corpus_ships_at_least_the_modern_selection() {
    let presets = bundled_presets();
    assert!(
        presets.len() >= 8,
        "the bundled MilkDrop corpus has only {} presets; the MIT M0Rf30 \
         modern selection is nine files and one (Tramonto sul Golfo) is \
         excluded because it needs MilkDrop's volumetric noise samplers \
         (`sampler_noisevol_lq/hq`), which our runtime does not implement",
        presets.len()
    );

    let names: BTreeSet<String> = presets
        .iter()
        .map(|path| {
            path.file_stem()
                .expect("a preset file stem")
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    assert!(
        names.contains("M0Rf30 - Aurora Cathedral"),
        "the imported corpus must include Aurora Cathedral, got {names:?}"
    );
    assert!(
        !names.contains("M0Rf30 - Tramonto sul Golfo"),
        "Tramonto sul Golfo must stay out of the corpus until the runtime \
         implements the 3D noise-volume samplers it depends on"
    );
}

#[test]
fn every_bundled_preset_compiles_in_the_milkdrop_runtime() {
    let failures = MilkFailureCache::new();
    let mut broken = Vec::new();

    for path in bundled_presets() {
        let name = path
            .file_stem()
            .expect("a preset file stem")
            .to_string_lossy()
            .into_owned();
        let source = fs::read_to_string(&path).expect("a UTF-8 preset");
        let document = match parse_milk(&source, &name) {
            Ok(document) => document,
            Err(error) => {
                broken.push(format!("{name}: parse failed: {error}"));
                continue;
            }
        };

        match compile_preset(&name, &document, &failures) {
            Ok(compiled) => {
                for (stage, shader) in [("warp", &compiled.warp), ("comp", &compiled.comp)] {
                    if !shader.wgsl.contains("fn main") {
                        broken.push(format!("{name}: {stage} shader produced no `fn main`"));
                    }
                }
            }
            Err(error) => broken.push(format!("{name}: {error:?}")),
        }
    }

    assert!(
        broken.is_empty(),
        "every bundled preset must compile on our MilkDrop runtime:\n{}",
        broken.join("\n")
    );
}

#[test]
fn every_bundled_preset_registers_as_a_module_with_unique_names() {
    let failures = MilkFailureCache::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();

    for path in bundled_presets() {
        let name = path
            .file_stem()
            .expect("a preset file stem")
            .to_string_lossy()
            .into_owned();
        let source = fs::read_to_string(&path).expect("a UTF-8 preset");
        let document = parse_milk(&source, &name).expect("a parsable bundled preset");
        assert!(
            compile_preset(&name, &document, &failures).is_ok(),
            "{name} must compile before its metadata is registered"
        );

        // The registry takes the module name from the file stem and the
        // Inspector props from the preset's own variables, so both must exist.
        let props = synthesise_props(&document);
        assert!(
            !props.is_empty(),
            "{name} must synthesise at least one prop so the Inspector can edit it"
        );
        let meta = meta_from_document(&document);
        assert!(
            !meta.author.is_empty(),
            "{name} must carry an author for the Gallery card"
        );
        assert!(
            seen.insert(name.clone()),
            "two bundled presets share the module name {name:?}"
        );
    }
}

#[test]
fn the_bundled_corpus_ships_its_mit_licence_text() {
    let licence = corpus_dir().join("LICENSE");
    let text = fs::read_to_string(&licence)
        .unwrap_or_else(|error| panic!("{} must be readable: {error}", licence.display()));
    assert!(
        text.contains("MIT License"),
        "{} must carry the upstream MIT licence text",
        licence.display()
    );
    assert!(
        text.contains("Gianluca Boiano"),
        "{} must name the preset author (Gianluca Boiano / M0Rf30)",
        licence.display()
    );
}
