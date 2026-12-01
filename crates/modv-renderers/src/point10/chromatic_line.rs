//! Compatibility path for the pre-batch-1 Chromatic Line port.
//!
//! The implementation moved into [`crate::point10::chromatic::line`] when the
//! ring-buffer simulation was factored out for ChromaticWave, but
//! `modv_renderers::point10::chromatic_line::{ChromaticLine, SyntheticSine}`
//! stays valid (the app's headless renderer uses it — `modv-app/src/headless.rs`).
//!
//! New code should import from [`crate::point10::chromatic`] directly.

pub use crate::point10::chromatic::SyntheticSine;
pub use crate::point10::chromatic::line::*;

#[cfg(test)]
mod tests {
    #[test]
    fn the_historical_path_still_exports_the_scene() {
        // Constructing needs a device, but the public types must resolve from
        // this path *and* be the canonical types (a duplicate struct/module
        // would have a different TypeId).
        fn _accepts(_: &crate::point10::chromatic_line::ChromaticLine) {}
        assert_eq!(
            std::any::TypeId::of::<crate::point10::chromatic_line::SyntheticSine>(),
            std::any::TypeId::of::<crate::point10::chromatic::SyntheticSine>(),
        );
        assert_eq!(
            std::any::TypeId::of::<crate::point10::chromatic_line::ChromaticLine>(),
            std::any::TypeId::of::<crate::point10::chromatic::line::ChromaticLine>(),
        );
    }
}
