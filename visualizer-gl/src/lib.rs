//! Native OpenGL / OpenGL ES 3.0 multi-pass visualizer renderer.
//!
//! Renders Rune's GLSL visualizer scenes directly on the host GL context
//! (for example Flutter's `FlTextureGL` on Linux) while reading `FrameSnapshot`
//! state in-process without serialization overhead.

pub mod cache;
pub mod ffi;
pub mod glsl;
pub mod renderer;
pub mod state;
