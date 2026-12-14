//! A Swiss poster: one character or word set larger than the cover and cropped by its edges,
//! over six columns, with a number and a caption in the top right corner. Half the covers
//! repeat the lettering as an outline a little up and to the right; the others cut one thin
//! band out of it and shift that band sideways in the accent colour.

use tiny_skia::{FillRule, LineCap, LineJoin};

use crate::canvas::{Canvas, Pen};
use crate::cx::Ctx;
use crate::lettering::{Face, Glyphs, word};
use crate::params::{BigGlyph, Lettering};

/// The baseline-to-baseline step of capital letters and of full-width characters, in ems.
const LATIN_STEP: f32 = 0.82;
const WIDE_STEP: f32 = 1.0;

pub(crate) fn draw(cx: &mut Ctx, p: &BigGlyph) {
    let glyphs = Glyphs::new();
    let (wf, hf) = (cx.wf as f32, cx.hf as f32);
    let r = &mut cx.rng;
    let outline = r.next() < 0.5;
    let ox = (cx.wf * r.range(0.04, 0.09)) as f32;
    let oy = (cx.hf * r.range(0.04, 0.09)) as f32;
    let band = (cx.hf * r.range(0.35, 0.6)) as f32;

    let (text, face) = match &p.lettering {
        Lettering::Word { word: id, language } => (
            word(id).map_or("", |w| w.text(*language)),
            Face::of(*language),
        ),
        Lettering::Number { digits } => (digits.as_str(), Face::Latin),
    };
    let lines: Vec<&str> = text.split('|').filter(|l| !l.is_empty()).collect();
    let mut chars = text.chars().filter(|&c| c != '|');
    let single = matches!((chars.next(), chars.next()), (Some(c), None) if !c.is_ascii());
    // the size of the em in pixels, the left end and the last baseline, and the line step
    let (size, x, base, step) = if single {
        let size = (cx.hf * r.range(0.95, 1.3)) as f32;
        let x = -(cx.wf * r.range(0.04, 0.24)) as f32;
        let base = (cx.hf * r.range(0.84, 1.04)) as f32;
        (size, x, base, 0.0)
    } else {
        let step = if text.is_ascii() {
            LATIN_STEP
        } else {
            WIDE_STEP
        };
        let n = lines.len().max(1) as f32;
        let widest = lines
            .iter()
            .map(|l| glyphs.width(l, face, Face::Latin))
            .fold(0.0f32, f32::max);
        let fit = if widest > 0.0 {
            wf * 1.06 / widest
        } else {
            0.0
        };
        let size = fit.min(hf * if n > 1.0 { 0.72 } else { 0.95 } / n / step);
        let base = (cx.hf * r.range(0.86, 1.0)) as f32;
        (size, -size * 0.05, base, size * step)
    };
    let lettering = |dx: f32, dy: f32| {
        let mut pen = Pen::new();
        let last = lines.len().saturating_sub(1);
        for (i, line) in lines.iter().enumerate() {
            let y = base - (last - i) as f32 * step + dy;
            glyphs.trace(&mut pen, line, face, Face::Latin, x + dx, y, size);
        }
        pen
    };

    let pal = &cx.pal;
    let fill = cx.enc.color(pal.at(pal.pick(0.72, 0.3)), 1.0);
    let echo = cx.enc.color(pal.at(pal.pick(0.42, 0.62)), 1.0);
    let rule = cx.enc.color(pal.ink, 0.2);
    let ink = cx.enc.color(pal.ink, 1.0);
    let acc = cx.enc.color(pal.acc, 1.0);
    let mut c = Canvas::new(&mut cx.pix);

    let mut columns = Pen::new();
    for i in 1..6 {
        let col = wf * i as f32 / 6.0;
        columns.move_to(col, 0.0);
        columns.line_to(col, hf);
    }
    c.stroke(
        columns,
        rule,
        (wf * 0.002).max(1.0),
        LineCap::Butt,
        LineJoin::Miter,
    );

    c.fill(lettering(0.0, 0.0), fill, FillRule::Winding);
    if outline {
        c.stroke(
            lettering(ox, -oy),
            echo,
            wf * 0.005,
            LineCap::Butt,
            LineJoin::Miter,
        );
    } else {
        c.save();
        let mut cut = Pen::new();
        cut.rect(0.0, band, wf, hf * 0.06);
        c.clip(cut);
        c.fill(lettering(wf * 0.03, 0.0), acc, FillRule::Winding);
        c.restore();
    }

    let right = wf * 0.93;
    for (text, face, size, y) in [
        (&p.corner_number, Face::Latin, wf * 0.12, hf * 0.17),
        (&p.caption, Face::LatinBold, wf * 0.042, hf * 0.235),
    ] {
        let width = glyphs.width(text, face, face) * size;
        let mut pen = Pen::new();
        glyphs.trace(&mut pen, text, face, face, right - width, y, size);
        c.fill(pen, ink, FillRule::Winding);
    }
}
