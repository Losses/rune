//! Native OpenGL / OpenGL ES 3.0 multi-pass visualizer renderer.
//!
//! Renders Rune's GLSL visualizer scenes directly on the host GL context
//! (for example Flutter's `FlTextureGL` on Linux) while reading `FrameSnapshot`
//! state in-process without serialization overhead.

pub mod cache;
pub mod covers;
mod crt_wall_gl;
pub mod fbo;
pub mod ffi;
pub mod glsl;
mod meadow_gl;
mod neon_street_gl;
pub mod renderer;
pub mod scenes;
pub mod state;

pub use renderer::TierRenderProfile;
