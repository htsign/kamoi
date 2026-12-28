//! Tells from the mouse input when a double click asks for the desktop menu.

use crate::menu::Point;

/// How far apart, in time and place, the parts of a double click may be, as Windows has it set.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// The longest time from the first press to the second, in milliseconds (`GetDoubleClickTime`).
    pub interval: u32,
    /// The whole width of the rectangle around the first press that the second has to be in (`SM_CXDOUBLECLK`).
    pub width: i32,
    /// The whole height of that rectangle (`SM_CYDOUBLECLK`).
    pub height: i32,
    /// How far the pointer may move sideways from a press before it is a drag (`SM_CXDRAG`).
    pub drag_x: i32,
    /// The same up and down (`SM_CYDRAG`).
    pub drag_y: i32,
}

#[derive(Clone, Copy, Debug)]
pub enum Input {
    LeftDown {
        at: Point,
        /// In milliseconds, starting over from 0 after `u32::MAX`.
        time: u32,
        /// Whether the press may be part of a double click.
        counts: bool,
    },
    Move(Point),
    LeftUp(Point),
    OtherDown,
}

// The bits of `RAWMOUSE::usButtonFlags` (`RI_MOUSE_BUTTON_*`), written out so that this builds on every system.
const LEFT_DOWN: u16 = 0x0001;
const LEFT_UP: u16 = 0x0002;
const RIGHT_DOWN: u16 = 0x0004;
const RIGHT_UP: u16 = 0x0008;
/// The middle button and the two at the side.
const OTHERS_DOWN: u16 = 0x0010 | 0x0040 | 0x0100;

/// Reads one report of a mouse (`RAWMOUSE::usButtonFlags`) as inputs, in the order to take them in. `LeftDown` and `LeftUp` stand
/// for the main button, which is the right one if `swapped`. `pressed` is whether a press is being followed
/// ([`Detector::is_pressed`]). A report that holds a press of another button gives `OtherDown` alone, so that nothing else in it can
/// complete a double click. `counts` is asked only for a press of the main button that is given.
pub fn inputs(
    flags: u16,
    swapped: bool,
    pressed: bool,
    at: Point,
    time: u32,
    counts: impl FnOnce() -> bool,
) -> impl Iterator<Item = Input> {
    let (down, up, secondary) = if swapped { (RIGHT_DOWN, RIGHT_UP, LEFT_DOWN) } else { (LEFT_DOWN, LEFT_UP, RIGHT_DOWN) };
    if flags & (secondary | OTHERS_DOWN) != 0 {
        return [Some(Input::OtherDown), None, None, None].into_iter().flatten();
    }
    let press = (flags & down != 0).then(|| Input::LeftDown { at, time, counts: counts() });
    let release = (flags & up != 0).then_some(Input::LeftUp(at));
    // (a report may hold both: the release ends the press under way if there is one, and the press in the same report if not)
    let (before, after) = if pressed { (release, None) } else { (None, release) };
    [pressed.then_some(Input::Move(at)), before, press, after].into_iter().flatten()
}

/// The place that `both` stands for, as `GetMessagePos` gives it: `x` in the low half and `y` in the high one.
pub fn point_of(both: u32) -> Point {
    // (signed: displays to the left of or above the main one)
    Point { x: i32::from(both as u16 as i16), y: i32::from((both >> 16) as u16 as i16) }
}

/// A press of the main button that may still become a click.
#[derive(Clone, Copy, Debug)]
struct Press {
    at: Point,
    time: u32,
    /// Whether its release completes a double click.
    second: bool,
}

/// Follows the mouse input to find double clicks.
#[derive(Debug, Default)]
pub struct Detector {
    press: Option<Press>,
    /// The press of a click that the next one may follow.
    first: Option<(Point, u32)>,
}

impl Detector {
    /// Whether a press is being followed, so that moves of the pointer matter.
    pub fn is_pressed(&self) -> bool {
        self.press.is_some()
    }

    /// Takes the next input. Returns where to open the menu when the input completes a double click: the place of the second
    /// release.
    pub fn input(&mut self, input: Input, limits: &Limits) -> Option<Point> {
        let dragged = |from: Point, to: Point| (to.x - from.x).abs() > limits.drag_x || (to.y - from.y).abs() > limits.drag_y;
        match input {
            Input::LeftDown { at, time, counts: true } => {
                let second = self.first.take().is_some_and(|(first, then)| {
                    let (left, top) = (first.x - limits.width / 2, first.y - limits.height / 2);
                    time.wrapping_sub(then) <= limits.interval
                        && (left..left + limits.width).contains(&at.x)
                        && (top..top + limits.height).contains(&at.y)
                });
                self.press = Some(Press { at, time, second });
            }
            Input::Move(to) => {
                if self.press.is_some_and(|press| dragged(press.at, to)) {
                    self.press = None;
                }
            }
            Input::LeftUp(at) => {
                let press = self.press.take().filter(|press| !dragged(press.at, at))?;
                if press.second {
                    return Some(at);
                }
                self.first = Some((press.at, press.time));
            }
            Input::LeftDown { counts: false, .. } | Input::OtherDown => *self = Self::default(),
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMITS: Limits = Limits { interval: 500, width: 4, height: 8, drag_x: 4, drag_y: 8 };

    fn down(x: i32, y: i32, time: u32) -> Input {
        Input::LeftDown { at: Point { x, y }, time, counts: true }
    }

    fn uncounted(x: i32, y: i32, time: u32) -> Input {
        Input::LeftDown { at: Point { x, y }, time, counts: false }
    }

    fn moved(x: i32, y: i32) -> Input {
        Input::Move(Point { x, y })
    }

    fn up(x: i32, y: i32) -> Input {
        Input::LeftUp(Point { x, y })
    }

    /// Which of the inputs, counted from 0, open the menu, and at which place.
    fn opened(inputs: &[Input]) -> Vec<(usize, Point)> {
        let mut detector = Detector::default();
        let mut opened = Vec::new();
        for (i, &input) in inputs.iter().enumerate() {
            opened.extend(detector.input(input, &LIMITS).map(|at| (i, at)));
        }
        opened
    }

    #[test]
    fn the_menu_opens_where_the_second_of_two_clicks_within_the_limits_is_released() {
        for (case, inputs, expected) in [
            ("the same place", &[down(10, 20, 0), up(10, 20), down(10, 20, 100), up(10, 20)][..], &[(3, Point { x: 10, y: 20 })][..]),
            ("the longest interval", &[down(10, 20, 0), up(10, 20), down(10, 20, 500), up(10, 20)], &[(3, Point { x: 10, y: 20 })]),
            (
                "the top left corner of the rectangle",
                &[down(10, 20, 0), up(10, 20), down(8, 16, 100), up(8, 16)],
                &[(3, Point { x: 8, y: 16 })],
            ),
            (
                "the bottom right corner of the rectangle",
                &[down(10, 20, 0), up(10, 20), down(11, 23, 100), up(11, 23)],
                &[(3, Point { x: 11, y: 23 })],
            ),
            (
                "the rectangle around the first press and not its release",
                &[down(10, 20, 0), up(13, 20), down(8, 20, 100), up(8, 20)],
                &[(3, Point { x: 8, y: 20 })],
            ),
            (
                "the time starting over in between",
                &[down(10, 20, u32::MAX - 50), up(10, 20), down(10, 20, 50), up(10, 20)],
                &[(3, Point { x: 10, y: 20 })],
            ),
            (
                "moves of the whole distance that is no drag yet",
                &[down(10, 20, 0), moved(14, 28), moved(10, 20), up(10, 20), down(10, 20, 100), moved(14, 28), moved(10, 20), up(10, 20)],
                &[(7, Point { x: 10, y: 20 })],
            ),
            ("a release beside the press", &[down(10, 20, 0), up(10, 20), down(10, 20, 100), up(11, 23)], &[(3, Point { x: 11, y: 23 })]),
        ] {
            assert_eq!(opened(inputs), expected, "{case}");
        }
    }

    #[test]
    fn clicks_that_make_no_double_click_do_not_open_the_menu_and_leave_the_next_double_click_to_open_it() {
        for (case, inputs, expected) in [
            (
                "a second press too late",
                &[down(10, 20, 0), up(10, 20), down(10, 20, 501), up(10, 20), down(10, 20, 601), up(10, 20)][..],
                &[(5, Point { x: 10, y: 20 })][..],
            ),
            (
                "a second press left of the rectangle",
                &[down(10, 20, 0), up(10, 20), down(7, 20, 100), up(7, 20), down(7, 20, 200), up(7, 20)],
                &[(5, Point { x: 7, y: 20 })],
            ),
            (
                "a second press on the right edge of the rectangle",
                &[down(10, 20, 0), up(10, 20), down(12, 20, 100), up(12, 20), down(12, 20, 200), up(12, 20)],
                &[(5, Point { x: 12, y: 20 })],
            ),
            (
                "a second press above the rectangle",
                &[down(10, 20, 0), up(10, 20), down(10, 15, 100), up(10, 15), down(10, 15, 200), up(10, 15)],
                &[(5, Point { x: 10, y: 15 })],
            ),
            (
                "a second press on the bottom edge of the rectangle",
                &[down(10, 20, 0), up(10, 20), down(10, 24, 100), up(10, 24), down(10, 24, 200), up(10, 24)],
                &[(5, Point { x: 10, y: 24 })],
            ),
            (
                "a first press dragged left and back",
                &[down(10, 20, 0), moved(5, 20), moved(10, 20), up(10, 20), down(10, 20, 100), up(10, 20), down(10, 20, 200), up(10, 20)],
                &[(7, Point { x: 10, y: 20 })],
            ),
            (
                "a second press dragged up and back",
                &[
                    down(10, 20, 0),
                    up(10, 20),
                    down(10, 20, 100),
                    moved(10, 11),
                    moved(10, 20),
                    up(10, 20),
                    down(10, 20, 1000),
                    up(10, 20),
                    down(10, 20, 1100),
                    up(10, 20),
                ],
                &[(9, Point { x: 10, y: 20 })],
            ),
            (
                "a release at the end of a drag down with no move seen",
                &[down(10, 20, 0), up(10, 29), down(10, 20, 100), up(10, 20), down(10, 20, 200), up(10, 20)],
                &[(5, Point { x: 10, y: 20 })],
            ),
            (
                "a first press that does not count",
                &[uncounted(10, 20, 0), up(10, 20), down(10, 20, 100), up(10, 20), down(10, 20, 200), up(10, 20)],
                &[(5, Point { x: 10, y: 20 })],
            ),
            (
                "a second press that does not count",
                &[
                    down(10, 20, 0),
                    up(10, 20),
                    uncounted(10, 20, 100),
                    up(10, 20),
                    down(10, 20, 200),
                    up(10, 20),
                    down(10, 20, 300),
                    up(10, 20),
                ],
                &[(7, Point { x: 10, y: 20 })],
            ),
            (
                "another button between the clicks",
                &[down(10, 20, 0), up(10, 20), Input::OtherDown, down(10, 20, 100), up(10, 20), down(10, 20, 200), up(10, 20)],
                &[(6, Point { x: 10, y: 20 })],
            ),
            (
                "another button during the first click",
                &[down(10, 20, 0), Input::OtherDown, up(10, 20), down(10, 20, 100), up(10, 20), down(10, 20, 200), up(10, 20)],
                &[(6, Point { x: 10, y: 20 })],
            ),
            (
                "another button during the second click",
                &[
                    down(10, 20, 0),
                    up(10, 20),
                    down(10, 20, 100),
                    Input::OtherDown,
                    up(10, 20),
                    down(10, 20, 200),
                    up(10, 20),
                    down(10, 20, 300),
                    up(10, 20),
                ],
                &[(8, Point { x: 10, y: 20 })],
            ),
            (
                "a third click right after a double click",
                &[down(10, 20, 0), up(10, 20), down(10, 20, 100), up(10, 20), down(10, 20, 200), up(10, 20), down(10, 20, 300), up(10, 20)],
                &[(3, Point { x: 10, y: 20 }), (7, Point { x: 10, y: 20 })],
            ),
            (
                "a release whose press was not seen",
                &[up(10, 20), down(10, 20, 0), up(10, 20), down(10, 20, 100), up(10, 20)],
                &[(4, Point { x: 10, y: 20 })],
            ),
        ] {
            assert_eq!(opened(inputs), expected, "{case}");
        }
    }

    // (`RI_MOUSE_*` as Windows documents them, written out again so that a wrong bit in the code under test shows)
    const LEFT_DOWN: u16 = 0x0001;
    const LEFT_UP: u16 = 0x0002;
    const RIGHT_DOWN: u16 = 0x0004;
    const RIGHT_UP: u16 = 0x0008;
    const MIDDLE_DOWN: u16 = 0x0010;
    const BUTTON_4_DOWN: u16 = 0x0040;
    const BUTTON_5_DOWN: u16 = 0x0100;
    const WHEEL: u16 = 0x0400;
    const HWHEEL: u16 = 0x0800;

    const AT: Point = Point { x: 10, y: 20 };

    /// Which of the reports (the button flags and how far right of `AT` the pointer is), counted from 0, open the menu, and at
    /// which place. `counts` is the answer for every press, and `step` the time from each report to the next.
    fn opened_by_reports(swapped: bool, counts: bool, step: usize, reports: &[(u16, i32)]) -> Vec<(usize, Point)> {
        let mut detector = Detector::default();
        let mut opened = Vec::new();
        for (i, (&(flags, right), time)) in reports.iter().zip((0..).step_by(step)).enumerate() {
            let at = Point { x: AT.x + right, y: AT.y };
            for input in inputs(flags, swapped, detector.is_pressed(), at, time, || counts) {
                opened.extend(detector.input(input, &LIMITS).map(|at| (i, at)));
            }
        }
        opened
    }

    #[test]
    fn reports_of_two_clicks_of_the_main_button_open_the_menu() {
        for (case, swapped, reports, expected) in [
            ("the left button", false, &[(LEFT_DOWN, 0), (LEFT_UP, 0), (LEFT_DOWN, 0), (LEFT_UP, 0)][..], 3),
            ("the right button when swapped", true, &[(RIGHT_DOWN, 0), (RIGHT_UP, 0), (RIGHT_DOWN, 0), (RIGHT_UP, 0)], 3),
            ("a press and its release in one report", false, &[(LEFT_DOWN | LEFT_UP, 0), (LEFT_DOWN | LEFT_UP, 0)], 1),
            ("a release and the next press in one report", false, &[(LEFT_DOWN, 0), (LEFT_DOWN | LEFT_UP, 0), (LEFT_UP, 0)], 2),
        ] {
            assert_eq!(opened_by_reports(swapped, true, 50, reports), [(expected, AT)], "{case}");
        }
    }

    #[test]
    fn reports_that_make_no_double_click_do_not_open_the_menu() {
        for (case, swapped, counts, step, reports) in [
            (
                "the right button between the clicks",
                false,
                true,
                50,
                &[(LEFT_DOWN, 0), (LEFT_UP, 0), (RIGHT_DOWN, 0), (LEFT_DOWN, 0), (LEFT_UP, 0)][..],
            ),
            (
                "the left button between the clicks when swapped",
                true,
                true,
                50,
                &[(RIGHT_DOWN, 0), (RIGHT_UP, 0), (LEFT_DOWN, 0), (RIGHT_DOWN, 0), (RIGHT_UP, 0)],
            ),
            (
                "the middle button between the clicks",
                false,
                true,
                50,
                &[(LEFT_DOWN, 0), (LEFT_UP, 0), (MIDDLE_DOWN, 0), (LEFT_DOWN, 0), (LEFT_UP, 0)],
            ),
            (
                "the first side button between the clicks",
                false,
                true,
                50,
                &[(LEFT_DOWN, 0), (LEFT_UP, 0), (BUTTON_4_DOWN, 0), (LEFT_DOWN, 0), (LEFT_UP, 0)],
            ),
            (
                "the second side button between the clicks",
                false,
                true,
                50,
                &[(LEFT_DOWN, 0), (LEFT_UP, 0), (BUTTON_5_DOWN, 0), (LEFT_DOWN, 0), (LEFT_UP, 0)],
            ),
            (
                "another button in the report of the first press",
                false,
                true,
                50,
                &[(LEFT_DOWN | RIGHT_DOWN, 0), (LEFT_UP, 0), (LEFT_DOWN, 0), (LEFT_UP, 0)],
            ),
            (
                "the pointer moved away and back during the second click",
                false,
                true,
                50,
                &[(LEFT_DOWN, 0), (LEFT_UP, 0), (LEFT_DOWN, 0), (0, 5), (0, 0), (LEFT_UP, 0)],
            ),
            ("a second press too late", false, true, 251, &[(LEFT_DOWN, 0), (LEFT_UP, 0), (LEFT_DOWN, 0), (LEFT_UP, 0)]),
            ("presses that do not count", false, false, 50, &[(LEFT_DOWN, 0), (LEFT_UP, 0), (LEFT_DOWN, 0), (LEFT_UP, 0)]),
            (
                "another button in the report of the second release",
                false,
                true,
                50,
                &[(LEFT_DOWN, 0), (LEFT_UP, 0), (LEFT_DOWN, 0), (LEFT_UP | RIGHT_DOWN, 0)],
            ),
        ] {
            assert_eq!(opened_by_reports(swapped, counts, step, reports), [], "{case}");
        }
    }

    #[test]
    fn reports_that_do_not_matter_give_no_input() {
        for (case, flags) in [
            ("a move while no press is followed", 0),
            ("the wheel", WHEEL),
            ("the sideways wheel", HWHEEL),
            ("the release of the right button", RIGHT_UP),
        ] {
            let given: Vec<Input> = inputs(flags, false, false, AT, 0, || true).collect();

            assert!(given.is_empty(), "{case}: {given:?}");
        }
    }

    #[test]
    fn whether_a_press_counts_is_asked_only_for_the_main_button() {
        for (case, flags, swapped, pressed, expected) in [
            ("a press of the left button", LEFT_DOWN, false, false, true),
            ("a press of the right button when swapped", RIGHT_DOWN, true, false, true),
            ("a press of another button", RIGHT_DOWN, false, false, false),
            ("a press of the main button with one of another button", LEFT_DOWN | RIGHT_DOWN, false, false, false),
            ("a release of the main button", LEFT_UP, false, true, false),
            ("a move during a press", 0, false, true, false),
        ] {
            let mut asked = false;
            let ask = || {
                asked = true;
                true
            };
            inputs(flags, swapped, pressed, AT, 0, ask).for_each(drop);

            assert_eq!(asked, expected, "{case}");
        }
    }

    #[test]
    fn a_place_is_read_with_its_signs() {
        for (case, both, expected) in [
            ("on the main display", 0x0014_000A, Point { x: 10, y: 20 }),
            ("to the left of the main display", 0x0014_FFF6, Point { x: -10, y: 20 }),
            ("above the main display", 0xFFEC_000A, Point { x: 10, y: -20 }),
        ] {
            assert_eq!(point_of(both), expected, "{case}");
        }
    }
}
