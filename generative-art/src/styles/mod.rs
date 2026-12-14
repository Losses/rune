//! One module per style. Each draws onto the context's cover and draws its chance decisions
//! from the context's random stream in a fixed order.

mod aura;
mod bauhaus;
mod big_glyph;
mod braid;
mod chladni;
mod dot_screen;
mod flow_field;
mod fog;
mod glow;
mod halftone;
mod harmonograph;
mod marble;
mod mesh_gradient;
mod mosaic;
mod offset_bands;
mod prism;
mod sequencer;
mod stripes;
mod truchet;
mod window_light;

use crate::cx::Ctx;
use crate::params::Style;

pub(crate) fn draw(cx: &mut Ctx, style: &Style) {
    match style {
        Style::Marble(p) => marble::draw(cx, p),
        Style::Chladni(p) => chladni::draw(cx, p),
        Style::Halftone(p) => halftone::draw(cx, p),
        Style::Truchet(p) => truchet::draw(cx, p),
        Style::Stripes(p) => stripes::draw(cx, p),
        Style::Prism(p) => prism::draw(cx, p),
        Style::OffsetBands(p) => offset_bands::draw(cx, p),
        Style::MeshGradient(p) => mesh_gradient::draw(cx, p),
        Style::Bauhaus(p) => bauhaus::draw(cx, p),
        Style::Sequencer(p) => sequencer::draw(cx, p),
        Style::Mosaic(p) => mosaic::draw(cx, p),
        Style::FlowField(p) => flow_field::draw(cx, p),
        Style::Aura(p) => aura::draw(cx, p),
        Style::Glow(p) => glow::draw(cx, p),
        Style::Harmonograph(p) => harmonograph::draw(cx, p),
        Style::Fog(p) => fog::draw(cx, p),
        Style::DotScreen(p) => dot_screen::draw(cx, p),
        Style::WindowLight(p) => window_light::draw(cx, p),
        Style::Braid(p) => braid::draw(cx, p),
        Style::BigGlyph(p) => big_glyph::draw(cx, p),
    }
}
