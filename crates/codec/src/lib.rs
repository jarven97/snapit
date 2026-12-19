//! Pure, cross-platform animation encoding (GIF89a, APNG), frame downscaling,
//! click-effect geometry, and recording configuration types shared by native
//! and WASM builds.

pub mod apng;
pub mod click_effects;
mod click_shapes;
pub mod gif_encode;
pub mod options;
pub mod scale;

pub use apng::encode_apng_bytes;
pub use click_effects::{
    ActiveClick, CLICK_COLOR, CLICK_DURATION, CLICK_PALETTE, ClickCanvas, visit_click_effect,
};
pub use gif_encode::encode_gif_bytes;
pub use options::{ClickEffect, ClickEffectGroup, RecordFormat, RecordOptions, RecordingSummary};
pub use scale::prepare;
