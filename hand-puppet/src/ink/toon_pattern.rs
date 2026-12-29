//! The few lines on the toon glove: the groove between the wrist and the rolled cuff, three short
//! strokes on the back and one round the ball of the thumb.

use super::cut::{curve, even, mm, on_spline};
use super::marks::{Depth, Mark, MarkStyle, Marks, Pattern};
use crate::glove::toon::{COLUMNS, open_hand, palm};
use crate::glove::{Cage, Surface, Topology};
use crate::math::{Frame, Vec3, vec3};
use crate::rig::Rig;

/// The middle of the back of the hand is this column of the cuff, and the groove starts there.
const FIRST_COLUMN: usize = 18;
/// How far down the groove is, in rows of the palm and the cuff.
const GROOVE_ROW: f32 = 9.4;

/// All marks of the toon glove.
pub fn toon_pattern(topology: &Topology, surface: &Surface, cage: &mut Cage, rig: &Rig) -> Marks {
    let bones = rig.pose(&open_hand(), &Frame::IDENTITY, &Frame::IDENTITY);
    cage.drape(&bones, 1.0);
    let pattern = Pattern::new(surface, cage, vec3(0.0, 0.0, 1.0));
    let last_row = topology.rows as i32 - 1;
    let on = |row: f32, column: f32| {
        on_spline(row, column, |r, c| {
            let point = palm(r.clamp(0, last_row) as usize, c as usize);
            pattern.controls[usize::from(point)]
        })
    };
    let round: Vec<Vec3> = (0..=COLUMNS)
        .map(|c| vec3(GROOVE_ROW, (c + FIRST_COLUMN) as f32, 0.0))
        .collect();
    const POINTS: usize = 3 * COLUMNS + 1;
    let round: Vec<Vec3> = curve(&round, POINTS * 3)
        .iter()
        .map(|p| on(p.x, p.y))
        .collect();
    let (pins, along) = pattern.press(even(&round, POINTS), None);
    let mut marks = vec![Mark {
        pins,
        along,
        style: MarkStyle::Groove,
        depth: Depth::Cuff,
        width: 1.0,
        fade: [0.0, 0.0],
    }];
    let mut stroke = |through: &[[f32; 3]], points: usize, up: f32, mark: Stroke| {
        let path = even(&curve(&mm(through), points * 3), points);
        let (pins, along) = pattern.press(path, Some(vec3(0.0, up, 0.0)));
        marks.push(Mark {
            pins,
            along,
            style: MarkStyle::Stroke { faces: mark.faces },
            depth: Depth::Always,
            width: mark.width,
            fade: mark.fade,
        });
    };
    let back = Stroke {
        width: 1.1,
        fade: [3.0, 20.0],
        faces: [0.32, 0.46],
    };
    stroke(
        &[
            [18.0, 24.0, -57.0],
            [16.4, 24.0, -45.0],
            [14.0, 24.0, -31.0],
        ],
        18,
        1.0,
        back,
    );
    stroke(
        &[[0.5, 25.0, -61.0], [0.3, 24.0, -48.0], [0.0, 23.0, -33.0]],
        18,
        1.0,
        back,
    );
    stroke(
        &[
            [-17.0, 24.0, -56.0],
            [-15.6, 24.0, -44.0],
            [-13.4, 24.0, -30.0],
        ],
        18,
        1.0,
        back,
    );
    let ball_of_thumb = Stroke {
        width: 1.05,
        fade: [7.0, 22.0],
        faces: [0.42, 0.54],
    };
    stroke(
        &[
            [21.0, -34.0, -46.0],
            [11.0, -36.0, -38.0],
            [6.5, -36.0, -26.0],
            [8.0, -36.0, -14.0],
        ],
        22,
        -1.0,
        ball_of_thumb,
    );
    Marks::new(marks)
}

/// How a stroke of the pen looks: how wide it is in outline widths, over how many millimetres its
/// ends thin out, and the cosines between which it comes when the hand turns.
#[derive(Clone, Copy)]
struct Stroke {
    width: f32,
    fade: [f32; 2],
    faces: [f32; 2],
}
