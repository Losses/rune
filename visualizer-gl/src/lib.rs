//! Native OpenGL / OpenGL ES 3.0 multi-pass visualizer renderer.
//!
//! Renders Rune's GLSL visualizer scenes directly on the host GL context
//! (for example Flutter's `FlTextureGL` on Linux) while reading `FrameSnapshot`
//! state in-process without serialization overhead.

pub mod cache;
pub mod cover_wall;
pub mod covers;
pub mod fbo;
pub mod ffi;
pub mod glsl;
pub mod lyrics;
mod meadow_gl;
pub(crate) mod mesh;
pub mod renderer;
pub mod scenes;
pub mod state;
pub mod upscale;
pub mod upscale_cnn_weights;
pub mod warmup;

pub use renderer::TierRenderProfile;
