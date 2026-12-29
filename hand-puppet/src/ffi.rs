//! The C interface of the hand, for a window that is not written in Rust.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr;
use std::slice;

use log::error;

use crate::acts::Act;
use crate::dancer::Dancer;
use crate::hand::{LEFT, RIGHT};
use crate::music::Music;
use crate::skin::SKINS;
use crate::style::Style;
use crate::view::{View, Window};

/// The number that lets the hand lie down, and the one that lets it end what it does. All other
/// numbers are those of [`Act::number`].
pub const SLEEP: i32 = -1;
pub const CALM: i32 = -2;

/// The glove that is shown. The dress glove can do and wear all the same, and is only for Rust.
const GLOVE: Style = Style::Toon;

/// Music that is said to be older than this, in seconds, is taken for music of this age.
const OLDEST: f64 = 0.25;

/// What a window needs to know of the hand besides the picture.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RuneHandState {
    /// How far the hand has walked to the right, in metres.
    pub travel: f32,
    /// 1 while an act is on and 0 while the hand only grooves or breathes.
    pub acting: u32,
    /// 1 while it hears music.
    pub hearing: u32,
}

/// A hand and its picture.
pub struct RuneHand {
    dancer: Dancer,
    view: View,
}

/// Runs `body` with the hand. A null pointer and a panic give `T::default()`.
unsafe fn with<T: Default>(hand: *mut RuneHand, body: impl FnOnce(&mut RuneHand) -> T) -> T {
    // SAFETY: the caller gives a pointer from `rune_hand_create` that nobody else uses now.
    let Some(hand) = (unsafe { hand.as_mut() }) else {
        return T::default();
    };
    catch_unwind(AssertUnwindSafe(|| body(hand))).unwrap_or_else(|_| {
        error!("the hand panicked");
        T::default()
    })
}

/// Makes a hand. `seed` decides which acts it chooses. Free it with [`rune_hand_destroy`].
#[unsafe(no_mangle)]
pub extern "C" fn rune_hand_create(seed: u64) -> *mut RuneHand {
    let made = catch_unwind(|| {
        let mut dancer = Dancer::new(GLOVE, seed);
        // The first step gives it its shape, so that it can be drawn at once.
        dancer.advance(1.0 / 60.0);
        Box::new(RuneHand {
            dancer,
            view: View::new(GLOVE),
        })
    });
    made.map_or(ptr::null_mut(), Box::into_raw)
}

/// Frees a hand.
///
/// # Safety
/// `hand` is null or comes from [`rune_hand_create`], and it is not used after this.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rune_hand_destroy(hand: *mut RuneHand) {
    if !hand.is_null() {
        // SAFETY: the box was made in `rune_hand_create`.
        drop(unsafe { Box::from_raw(hand) });
    }
}

/// Lets the hand hear the music: `length` values as [`Music::from_signal`] reads them, which are
/// `age` seconds old when they are seen in the picture. Returns false for a signal that it does not
/// understand.
///
/// # Safety
/// `hand` is null or a hand that nobody else uses now, and `signal` points to `length` values.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rune_hand_hear(
    hand: *mut RuneHand,
    signal: *const f32,
    length: usize,
    age: f64,
) -> bool {
    if signal.is_null() {
        return false;
    }
    // SAFETY: the caller promises `length` values.
    let signal = unsafe { slice::from_raw_parts(signal, length) };
    let hear = |hand: &mut RuneHand| {
        let age = if age.is_finite() {
            age.clamp(0.0, OLDEST)
        } else {
            0.0
        };
        let music = Music::from_signal(signal);
        if let Some(music) = &music {
            hand.dancer.hear(music, age);
        }
        music.is_some()
    };
    // SAFETY: as the caller promises.
    unsafe { with(hand, hear) }
}

/// Does the act with this number, or [`SLEEP`] or [`CALM`]. Returns false for any other number.
///
/// # Safety
/// `hand` is null or a hand that nobody else uses now.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rune_hand_play(hand: *mut RuneHand, number: i32) -> bool {
    let play = |hand: &mut RuneHand| match number {
        SLEEP => {
            hand.dancer.sleep();
            true
        }
        CALM => {
            hand.dancer.calm();
            true
        }
        _ => {
            let act = u32::try_from(number).ok().and_then(Act::from_number);
            if let Some(act) = act {
                hand.dancer.play(act);
            }
            act.is_some()
        }
    };
    // SAFETY: as the caller promises.
    unsafe { with(hand, play) }
}

/// Puts on the glove with this place in [`SKINS`] and its decoration. Returns false when there is
/// none.
///
/// # Safety
/// `hand` is null or a hand that nobody else uses now.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rune_hand_wear(hand: *mut RuneHand, skin: u32) -> bool {
    let wear = |hand: &mut RuneHand| {
        let skin = SKINS.get(skin as usize);
        if let Some(skin) = skin {
            hand.view.skin = *skin;
            for h in [LEFT, RIGHT] {
                hand.dancer.puppet.decorations.wear(h, skin.decoration);
            }
        }
        skin.is_some()
    };
    // SAFETY: as the caller promises.
    unsafe { with(hand, wear) }
}

/// Lets `seconds` pass. The hand may walk `left` metres to the left of where it is now and `right`
/// metres to the right.
///
/// # Safety
/// `hand` is null or a hand that nobody else uses now.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rune_hand_advance(
    hand: *mut RuneHand,
    seconds: f64,
    left: f32,
    right: f32,
) -> RuneHandState {
    let advance = |hand: &mut RuneHand| {
        let dancer = &mut hand.dancer;
        dancer.puppet.leeway = [left.max(0.0), right.max(0.0)];
        if seconds > 0.0 {
            dancer.advance(seconds);
        }
        RuneHandState {
            travel: dancer.puppet.travel,
            acting: u32::from(!dancer.is_free()),
            hearing: u32::from(dancer.hears_music()),
        }
    };
    // SAFETY: as the caller promises.
    unsafe { with(hand, advance) }
}

/// Where in the picture something is, in pixels from the top left. Without a size there is nothing.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RuneHandPart {
    pub left: u32,
    pub top: u32,
    pub width: u32,
    pub height: u32,
}

/// Draws the hand in a picture of `width` times `height` pixels that shows `half_height` metres
/// above and below its middle. Only the part that has something in it is written to `into`, row by
/// row from the top without gaps, as premultiplied RGBA.
///
/// # Safety
/// `hand` is null or a hand that nobody else uses now, and `into` has room for the whole picture,
/// four bytes a pixel.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rune_hand_draw(
    hand: *mut RuneHand,
    width: u32,
    height: u32,
    half_height: f32,
    into: *mut u8,
) -> RuneHandPart {
    const LARGEST: u32 = 4096;
    let sizes = 1..=LARGEST;
    if into.is_null() || !(sizes.contains(&width) && sizes.contains(&height) && half_height > 0.0) {
        return RuneHandPart::default();
    }
    let window = Window {
        width: width as usize,
        height: height as usize,
        middle: [BESIDE, half_height - BELOW],
        half_height,
    };
    let draw = |hand: &mut RuneHand| {
        hand.view.draw(&hand.dancer.puppet, &window);
        let picture = hand.view.fade_below(FADES);
        let part = picture.filled();
        let row = part.width * 4;
        for (y, pixels) in picture.rows(part).enumerate() {
            // SAFETY: the part is not larger than the picture, for which there is room.
            unsafe { ptr::copy_nonoverlapping(pixels.as_ptr().cast(), into.add(y * row), row) };
        }
        RuneHandPart {
            left: part.left as u32,
            top: part.top as u32,
            width: part.width as u32,
            height: part.height as u32,
        }
    };
    // SAFETY: as the caller promises.
    unsafe { with(hand, draw) }
}

/// How far the middle of the picture is to the right of a resting hand, in metres.
const BESIDE: f32 = 0.026;
/// How far the lower edge of the picture is below the middle between the hands, in metres.
const BELOW: f32 = 0.150;
/// The part of the picture at its lower edge where a hand fades that comes from below.
const FADES: f32 = 0.023;

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;
    use crate::deco::Decoration;

    const WIDE: u32 = 110;
    const HIGH: u32 = 85;

    /// The whole picture of a hand.
    ///
    /// # Safety
    /// `hand` is a hand that nobody else uses now.
    unsafe fn draw(hand: *mut RuneHand) -> Vec<[u8; 4]> {
        let mut into = vec![7u8; (WIDE * HIGH * 4) as usize];
        // SAFETY: there is room for the whole picture.
        let part = unsafe { rune_hand_draw(hand, WIDE, HIGH, 0.149, into.as_mut_ptr()) };
        let [left, top, width, height] =
            [part.left, part.top, part.width, part.height].map(|v| v as usize);
        // Nothing is written behind the part.
        assert!(into[width * height * 4..].iter().all(|v| *v == 7));
        let mut picture = vec![[0; 4]; (WIDE * HIGH) as usize];
        for (i, pixel) in into.as_chunks().0[..width * height].iter().enumerate() {
            picture[(top + i / width) * WIDE as usize + left + i % width] = *pixel;
        }
        picture
    }

    #[test]
    fn a_hand_plays_and_is_drawn() {
        let hand = rune_hand_create(1);
        // SAFETY: the hand is only used here.
        unsafe {
            assert!(rune_hand_play(hand, Act::Rock.number() as i32));
            assert!(!rune_hand_play(hand, 999));
            let mut state = RuneHandState::default();
            for _ in 0..60 {
                state = rune_hand_advance(hand, 1.0 / 60.0, 0.0, 0.0);
            }
            assert_eq!(state.acting, 1);
            let pixels = draw(hand);
            let solid = pixels.iter().filter(|p| p[3] == 255).count();
            assert!((300..5000).contains(&solid), "{solid}");
            assert!(pixels.iter().all(|p| p[..3].iter().all(|c| *c <= p[3])));
            let lowest = &pixels[((HIGH - 1) * WIDE) as usize..];
            assert!(lowest.iter().all(|p| *p == [0; 4]));
            let nothing = RuneHandPart::default();
            let mut into = [0; 4];
            assert_eq!(
                rune_hand_draw(hand, 0, HIGH, 0.149, into.as_mut_ptr()),
                nothing
            );
            assert_eq!(rune_hand_draw(hand, 1, 1, 0.149, ptr::null_mut()), nothing);
            assert!(!rune_hand_hear(hand, [0.0].as_ptr(), 1, 0.0));
            rune_hand_destroy(hand);
        }
    }

    #[test]
    fn a_new_hand_has_its_shape_at_once() {
        let hand = rune_hand_create(1);
        let solid = |hand| {
            // SAFETY: the hand is only used here.
            unsafe { draw(hand) }.iter().filter(|p| p[3] == 255).count()
        };
        let first = solid(hand);
        // SAFETY: as above.
        unsafe { rune_hand_advance(hand, 1.0 / 60.0, 0.0, 0.0) };
        assert!(first.abs_diff(solid(hand)) * 20 < first);
        // SAFETY: as above.
        unsafe { rune_hand_destroy(hand) };
    }

    #[test]
    fn every_glove_has_another_colour() {
        let hand = rune_hand_create(1);
        let mut colors = Vec::new();
        // SAFETY: the hand is only used here.
        unsafe {
            for skin in 0..SKINS.len() as u32 {
                assert!(rune_hand_wear(hand, skin));
                let pixels = draw(hand);
                let mut counts = HashMap::new();
                for p in pixels.iter().filter(|p| p[3] == 255) {
                    *counts.entry(*p).or_insert(0) += 1;
                }
                let most = counts.into_iter().max_by_key(|c| c.1).unwrap().0;
                assert!(!colors.contains(&most));
                colors.push(most);
            }
            assert!(!rune_hand_wear(hand, SKINS.len() as u32));
            rune_hand_destroy(hand);
        }
    }

    #[test]
    fn every_colour_has_a_decoration_of_its_own() {
        let mut worn: Vec<Decoration> = SKINS.iter().map(|skin| skin.decoration).collect();
        assert_eq!(worn[0], Decoration::None);
        worn.sort_by_key(|deco| Decoration::ALL.iter().position(|d| d == deco));
        assert_eq!(worn, Decoration::ALL);
    }

    #[test]
    fn a_glove_puts_its_decoration_on_both_hands() {
        let hand = rune_hand_create(1);
        // SAFETY: the hand is only used here.
        unsafe {
            for (number, skin) in SKINS.iter().enumerate().rev() {
                assert!(rune_hand_wear(hand, number as u32));
                rune_hand_advance(hand, 1.0 / 60.0, 0.0, 0.0);
                let worn = &(*hand).dancer.puppet.decorations;
                assert_eq!([LEFT, RIGHT].map(|h| worn.worn(h)), [skin.decoration; 2]);
            }
            rune_hand_destroy(hand);
        }
    }

    /// The picture of the assistant's window at half its size.
    const WINDOW: [u32; 2] = [170, 180];
    const HALF_HEIGHT: f32 = 0.2364;

    /// The first and the last column and the first and the last row in which a hand is seen.
    ///
    /// # Safety
    /// `hand` is a hand that nobody else uses now.
    unsafe fn seen(hand: *mut RuneHand) -> [usize; 4] {
        let [width, height] = WINDOW;
        let mut into = vec![0u8; (width * height * 4) as usize];
        // SAFETY: there is room for the whole picture.
        let part = unsafe { rune_hand_draw(hand, width, height, HALF_HEIGHT, into.as_mut_ptr()) };
        let mut out = [usize::MAX, 0, usize::MAX, 0];
        for (i, pixel) in into.as_chunks::<4>().0.iter().enumerate() {
            if i < (part.width * part.height) as usize && pixel[3] > 24 {
                let x = part.left as usize + i % part.width as usize;
                let y = part.top as usize + i / part.width as usize;
                out = [out[0].min(x), out[1].max(x), out[2].min(y), out[3].max(y)];
            }
        }
        out
    }

    /// Panics when a hand gets to an edge of the picture, where it would be cut.
    unsafe fn is_whole(hand: *mut RuneHand, what: &str) {
        // SAFETY: as the caller promises.
        let [left, right, top, bottom] = unsafe { seen(hand) };
        let [width, height] = WINDOW.map(|v| v as usize);
        let whole = left > 1 && right + 2 < width && top > 1 && bottom + 6 < height;
        assert!(whole, "{what}: {left} to {right} and {top} to {bottom}");
    }

    #[test]
    fn a_hand_that_rests_is_where_the_window_wants_it_and_whole() {
        let hand = rune_hand_create(1);
        // SAFETY: the hand is only used here.
        unsafe {
            for _ in 0..60 {
                rune_hand_advance(hand, 1.0 / 60.0, 0.0, 0.0);
            }
            let [left, right, top, bottom] = seen(hand);
            // That is (150, 252) in a window of 340 times 360.
            assert!((left + right).abs_diff(150) < 4, "{left} to {right}");
            assert!((top + bottom).abs_diff(252) < 4, "{top} to {bottom}");
            // After some minutes it takes a nap.
            for i in 0..3000 {
                rune_hand_advance(hand, 0.1, 0.0, 0.0);
                if i % 10 == 0 {
                    is_whole(hand, "in the silence");
                }
            }
            assert!((*hand).dancer.naps());
            rune_hand_destroy(hand);
        }
    }

    #[test]
    fn a_hand_that_dances_is_never_cut() {
        let hand = rune_hand_create(1);
        // SAFETY: the hand is only used here.
        unsafe {
            for energy in [0.1, 0.5, 0.9] {
                for i in 0..60 * 150 {
                    let clock = i as f32 / 30.0;
                    let mut signal = [0.0; 62];
                    for (place, value) in [
                        (1, 1.0),
                        (41, clock),
                        (42, 4.0),
                        (43, 1.0),
                        (44, energy),
                        (45, energy),
                        (48, -1.0),
                        (58, 120.0),
                        (61, 1.0),
                    ] {
                        signal[place] = value;
                    }
                    assert!(rune_hand_hear(hand, signal.as_ptr(), signal.len(), 0.0));
                    rune_hand_advance(hand, 1.0 / 60.0, 0.4, 0.4);
                    if i % 12 == 0 {
                        is_whole(hand, "to music");
                    }
                }
            }
            // What the window offers to those who ask for a dance.
            for act in [
                Act::Stroll,
                Act::DanceSnaps,
                Act::Vogue,
                Act::JazzHand,
                Act::DanceHorns,
                Act::Drum,
                Act::RideWave,
                Act::Conduct,
                Act::SmallHeart,
            ] {
                assert!(rune_hand_play(hand, act.number() as i32));
                while rune_hand_advance(hand, 1.0 / 60.0, 0.4, 0.4).acting != 0 {
                    is_whole(hand, &act.name());
                }
            }
            rune_hand_destroy(hand);
        }
    }

    #[test]
    fn no_hand_does_nothing() {
        // SAFETY: null is allowed everywhere.
        unsafe {
            assert!(!rune_hand_play(ptr::null_mut(), 0));
            let part = rune_hand_draw(ptr::null_mut(), 1, 1, 0.1, [0; 4].as_mut_ptr());
            assert_eq!(part, RuneHandPart::default());
            rune_hand_destroy(ptr::null_mut());
        }
    }
}
