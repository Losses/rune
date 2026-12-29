//! The things that hands hold, pull, press and drop.

mod brush;
mod button;
mod card;
mod carrot;
mod cigar;
mod crumbs;
mod easel;
mod egg;
mod fingertip;
mod flower;
mod hearts;
mod lamp;
mod necklace;
mod pencil;
mod sizes;
mod sparks;
mod switch;
mod vessel;
mod wand;
mod whirl;

pub use easel::{Dye, Easel, Faces, Pen, Tone, pen, spline};
pub use necklace::LARGEST;
pub use sparks::Spark;

use brush::Brush;
use button::Button;
use card::Card;
use carrot::Carrot;
use cigar::Cigar;
use egg::Egg;
use fingertip::Fingertip;
use flower::Flower;
use hearts::Hearts;
use lamp::Lamp;
use necklace::Necklace;
use pencil::Pencil;
use sizes::Sizes;
use sparks::Sparks;
use switch::Switch;
use vessel::{Tea, Vase};
use wand::Wand;

use crate::cloth::Cloth;
use crate::hand::Hand;
use crate::math::Vec3;
use crate::puppet::Puppet;
use crate::rig::Rig;

/// Everything that can be in a hand. Nothing of it is seen before it is taken.
pub struct Props {
    pub pencil: Pencil,
    pub wand: Wand,
    pub card: Card,
    pub flower: Flower,
    pub tea: Tea,
    pub brush: Brush,
    pub cigar: Cigar,
    pub vase: Vase,
    pub fingertip: Fingertip,
    pub carrot: Carrot,
    pub egg: Egg,
    pub hearts: Hearts,
    pub lamp: Lamp,
    pub switch: Switch,
    pub button: Button,
    pub necklace: Necklace,
    pub sparks: Sparks,
}

/// How far a place is above a prop that nothing goes into, in metres, and the way out of it. Under
/// 0 the place is inside.
#[derive(Clone, Copy, Debug)]
pub struct Wall {
    pub above: f32,
    pub out: Vec3,
}

impl Wall {
    /// The top of a box `half` its size round the middle of its foot, for a place `at` in its own
    /// coordinates. The second one is up. `scale` is the metres of its units.
    fn of_box(at: [f32; 3], half: [f32; 3], scale: f32, out: Vec3) -> Option<Self> {
        const DEEP: f32 = -20.0;
        let [x, y, z] = at;
        let aside = (x.abs() - half[0]).max(0.0);
        let along = (z.abs() - half[2]).max(0.0);
        let high = y - half[1];
        let above = if high > 0.0 {
            aside.hypot(along).hypot(high)
        } else if aside > 0.0 || along > 0.0 {
            aside.hypot(along)
        } else {
            high
        };
        (y > DEEP).then_some(Self {
            above: above * scale,
            out,
        })
    }

    fn nearer(a: Option<Self>, b: Option<Self>) -> Option<Self> {
        match (a, b) {
            (Some(a), Some(b)) => Some(if b.above < a.above { b } else { a }),
            (a, b) => a.or(b),
        }
    }
}

/// Goes from 0 to 1 while a thing is there and back when it is not, each with its own speed.
fn grow(grown: &mut f32, shown: bool, dt: f32, comes: f32, goes: f32) {
    let (goal, speed) = if shown { (1.0, comes) } else { (0.0, goes) };
    *grown += (goal - *grown) * (1.0 - (-dt * speed).exp());
}

/// Something heavy that follows a point and swings when the point stops.
#[derive(Clone, Copy, Debug, Default)]
struct Lag {
    now: Vec3,
    speed: Vec3,
    /// Where the point was in the frame before.
    was: Vec3,
}

impl Lag {
    const fn at(p: Vec3) -> Self {
        Self {
            now: p,
            speed: Vec3::ZERO,
            was: p,
        }
    }

    /// `spring` says how fast it follows, and `damping` how soon it is still, 1 for at once.
    fn follow(&mut self, to: Vec3, spring: f32, damping: f32, dt: f32) {
        let goes = if dt > 0.0 {
            (to - self.was) * (1.0 / dt)
        } else {
            Vec3::ZERO
        };
        let steps = (dt * 240.0).ceil().max(1.0);
        let h = dt / steps;
        for i in 1..=steps as usize {
            let at = self.was.lerp(to, i as f32 / steps);
            let force = (at - self.now) * (spring * spring)
                + (goes - self.speed) * (2.0 * damping * spring);
            self.speed += force * h;
            self.now += self.speed * h;
        }
        self.was = to;
    }
}

impl Props {
    pub fn new(rig: &Rig) -> Self {
        let size = Sizes::of(rig.style());
        Self {
            pencil: Pencil::new(&size.pencil, size.web),
            wand: Wand::new(&size.wand),
            card: Card::new(&size.card),
            flower: Flower::new(&size.flower),
            tea: Tea::new(rig, &size.tea),
            brush: Brush::new(&size.brush, size.web),
            cigar: Cigar::new(&size.cigar),
            vase: Vase::new(rig, &size.vase, &size.flower),
            fingertip: Fingertip::default(),
            carrot: Carrot::new(&size.carrot),
            egg: Egg::new(size.salt),
            hearts: Hearts::default(),
            lamp: Lamp::new(&size.lamp),
            switch: Switch::new(&size.switch),
            button: Button::new(&size.button),
            necklace: Necklace::new(size.pearls),
            sparks: Sparks::default(),
        }
    }

    /// The hands let go of everything.
    pub fn put_down(&mut self) {
        self.pencil.put_down();
        self.wand.shown = false;
        self.card.shown = false;
        self.flower.put_down();
        self.tea.shown = false;
        self.brush.put_down();
        self.cigar.put_down();
        self.vase.shown = false;
        self.fingertip.hide();
        self.carrot.shown = false;
        self.egg.shown = false;
        self.hearts.put_down();
        self.lamp.put_down();
        self.switch.put_down();
        self.button.put_down();
        self.necklace.put_down();
    }

    /// Everything goes where the hands have taken it in the last `dt` seconds.
    pub(crate) fn step(p: &mut Puppet, dt: f32) {
        let Puppet {
            props,
            hands,
            rig,
            cage,
            cloth,
            now,
            ..
        } = p;
        props.pencil.step(hands, dt);
        props.wand.step(hands, dt);
        props.card.step(hands, dt);
        props.flower.step(hands, dt);
        props.tea.step(hands, dt);
        props.brush.step(hands, dt);
        props.cigar.step(hands, dt);
        props.vase.step(hands, dt);
        props.carrot.step(hands, dt);
        props.egg.step(dt);
        props.hearts.step(dt);
        props.lamp.step(hands, dt);
        let flipped = props.switch.step(hands, dt);
        props.button.step(hands, dt);
        let lay = |cloth: &mut Cloth, h: usize, hand: &Hand| cloth.lay(h, hand, cage, *now);
        let taut = props.necklace.step(hands, cloth, lay, rig, dt);
        props.sparks.step(dt);
        if let Some(on) = flipped {
            p.light_switched(on);
        }
        if taut {
            p.necklace_is_taut();
        }
    }

    /// The solid prop that is nearest to a place.
    pub(crate) fn wall(&self, at: Vec3) -> Option<Wall> {
        Wall::nearer(self.switch.wall(at), self.button.wall(at))
    }

    /// Whether there is anything that [`Self::wall`] knows.
    pub(crate) fn has_walls(&self) -> bool {
        self.switch.is_solid() || self.button.is_solid()
    }

    pub fn draw(&self, easel: &mut Easel, hands: &[Hand; 2], covered: [bool; 2]) {
        self.draw_things(easel);
        self.fingertip.draw(easel, hands, covered);
        self.hearts.draw(easel);
        self.necklace.draw(easel);
        self.sparks.draw(easel);
    }

    /// Everything that takes up room.
    pub(crate) fn draw_solid(&self, easel: &mut Easel) {
        self.draw_things(easel);
        if !self.necklace.is_worn() {
            self.necklace.draw(easel);
        }
    }

    fn draw_things(&self, easel: &mut Easel) {
        self.pencil.draw(easel);
        self.wand.draw(easel);
        self.card.draw(easel);
        self.flower.draw(easel);
        self.tea.draw(easel);
        self.brush.draw(easel);
        self.cigar.draw(easel);
        self.vase.draw(easel);
        self.carrot.draw(easel);
        self.egg.draw(easel);
        self.lamp.draw(easel);
        self.switch.draw(easel);
        self.button.draw(easel);
    }
}
