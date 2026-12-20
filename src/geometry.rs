//! Where a window snaps to, and whether a drag is a move or a resize. No Windows API here, so it is tested on any OS.

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Rect {
    pub const fn new(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Self { left, top, right, bottom }
    }

    pub const fn width(&self) -> i32 {
        self.right - self.left
    }

    pub const fn height(&self) -> i32 {
        self.bottom - self.top
    }

    pub const fn is_empty(&self) -> bool {
        self.width() <= 0 || self.height() <= 0
    }

    /// Mirrors the rectangle on the diagonal, so that the code for vertical lines also serves horizontal ones.
    const fn transposed(self) -> Self {
        Self::new(self.top, self.left, self.bottom, self.right)
    }
}

/// The edges being dragged in a resize.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Edges {
    pub left: bool,
    pub top: bool,
    pub right: bool,
    pub bottom: bool,
}

/// What the user is doing with a window, told only from how its rectangle has changed since the button went down.
///
/// The move/size events do not say which of the two it is, and the size alone does not tell either: it also changes when a
/// maximized or arranged window is dragged off its place, and when a window crosses to a display with another DPI.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Gesture {
    #[default]
    Undecided,
    Move,
    Resize(Edges),
}

impl Gesture {
    /// In a resize, at least one edge of each axis stays where it was. In a move, both edges of some axis leave. The first
    /// answer stays; a resize only gathers edges (an app that keeps its aspect ratio moves a second one).
    pub fn update(self, start: Rect, now: Rect) -> Self {
        let mut edges = match self {
            Gesture::Move => return self,
            Gesture::Undecided => Edges::default(),
            Gesture::Resize(edges) => edges,
        };
        let (l, t) = (now.left != start.left, now.top != start.top);
        let (r, b) = (now.right != start.right, now.bottom != start.bottom);
        if self == Gesture::Undecided && ((l && r) || (t && b)) {
            return Gesture::Move;
        }
        if !(l || t || r || b) {
            return self;
        }
        edges.left |= l;
        edges.top |= t;
        edges.right |= r;
        edges.bottom |= b;
        Gesture::Resize(edges)
    }
}

/// A vertical line that an edge may snap to.
struct Line {
    x: i32,
    /// The part of the line the user can see, from top to bottom.
    span: (i32, i32),
    /// Whether a left edge / a right edge may come to rest on it.
    for_left: bool,
    for_right: bool,
}

/// The vertical lines of the displays' work areas and of the other windows. `windows` is in z-order, front first.
fn lines(work_areas: &[Rect], windows: &[Rect]) -> Vec<Line> {
    let mut out = Vec::new();
    for a in work_areas {
        let span = (a.top, a.bottom);
        out.push(Line { x: a.left, span, for_left: true, for_right: false });
        out.push(Line { x: a.right, span, for_left: false, for_right: true });
    }
    for (i, w) in windows.iter().enumerate() {
        let in_front = &windows[..i];
        // (the pixel column just inside the edge is what must be visible)
        for (x, column) in [(w.left, w.left), (w.right, w.right - 1)] {
            for span in visible_parts((w.top, w.bottom), column, in_front) {
                out.push(Line { x, span, for_left: true, for_right: true });
            }
        }
    }
    out
}

/// The parts of `span` in the pixel column `x` that no window of `in_front` covers.
fn visible_parts(span: (i32, i32), x: i32, in_front: &[Rect]) -> Vec<(i32, i32)> {
    let mut parts = vec![span];
    for w in in_front.iter().filter(|w| w.left <= x && x < w.right) {
        parts = parts
            .into_iter()
            .flat_map(|(a, b)| [(a, b.min(w.top)), (a.max(w.bottom), b)])
            .filter(|(a, b)| a < b)
            .collect();
    }
    parts
}

/// How far the left or the right edge of `rect` has to go to the nearest line within `distance` px, for the edges named.
fn nearest(rect: Rect, left: bool, right: bool, lines: &[Line], distance: i32) -> Option<i32> {
    lines
        .iter()
        .filter(|l| l.span.0 <= rect.bottom + distance && rect.top - distance <= l.span.1)
        .flat_map(|l| [(left && l.for_left).then_some(l.x - rect.left), (right && l.for_right).then_some(l.x - rect.right)])
        .flatten()
        .filter(|d| d.abs() <= distance)
        .min_by_key(|d| d.abs())
}

fn transposed(rects: &[Rect]) -> Vec<Rect> {
    rects.iter().map(|r| r.transposed()).collect()
}

/// The offset that brings a dropped window to rest against what is within `distance` px of it.
pub fn snap_move(rect: Rect, work_areas: &[Rect], windows: &[Rect], distance: i32) -> (i32, i32) {
    let dx = nearest(rect, true, true, &lines(work_areas, windows), distance);
    let dy = nearest(rect.transposed(), true, true, &lines(&transposed(work_areas), &transposed(windows)), distance);
    (dx.unwrap_or(0), dy.unwrap_or(0))
}

/// The rectangle after a resize in which only the dragged `edges` may snap.
pub fn snap_resize(rect: Rect, edges: Edges, work_areas: &[Rect], windows: &[Rect], distance: i32) -> Rect {
    let vertical = lines(work_areas, windows);
    let horizontal = lines(&transposed(work_areas), &transposed(windows));
    let side = rect.transposed();
    let to = |r: Rect, first: bool, on: bool, lines: &[Line]| {
        if on { nearest(r, first, !first, lines, distance).unwrap_or(0) } else { 0 }
    };
    let snapped = Rect::new(
        rect.left + to(rect, true, edges.left, &vertical),
        rect.top + to(side, true, edges.top, &horizontal),
        rect.right + to(rect, false, edges.right, &vertical),
        rect.bottom + to(side, false, edges.bottom, &horizontal),
    );
    if snapped.is_empty() { rect } else { snapped }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: Rect = Rect::new(0, 0, 1920, 1040);

    fn at(x: i32, y: i32, w: i32, h: i32) -> Rect {
        Rect::new(x, y, x + w, y + h)
    }

    #[test]
    fn snaps_to_a_screen_corner() {
        assert_eq!(snap_move(at(8, -7, 400, 300), &[SCREEN], &[], 10), (-8, 7));
        assert_eq!(snap_move(at(1514, 745, 400, 300), &[SCREEN], &[], 10), (6, -5));
    }

    #[test]
    fn the_distance_is_inclusive_and_nothing_further_snaps() {
        assert_eq!(snap_move(at(10, 500, 400, 300), &[SCREEN], &[], 10), (-10, 0));
        assert_eq!(snap_move(at(11, 500, 400, 300), &[SCREEN], &[], 10), (0, 0));
    }

    #[test]
    fn snaps_beside_another_window_and_lines_up_with_it() {
        let other = at(500, 200, 400, 300);
        assert_eq!(snap_move(at(906, 195, 400, 600), &[SCREEN], &[other], 10), (-6, 5));
    }

    #[test]
    fn a_window_far_away_on_the_other_axis_does_not_attract() {
        let other = at(500, 100, 400, 100);
        assert_eq!(snap_move(at(905, 500, 400, 300), &[SCREEN], &[other], 10), (0, 0));
    }

    #[test]
    fn the_nearest_line_wins() {
        let others = [at(100, 200, 400, 300), at(96, 600, 400, 300)];
        assert_eq!(snap_move(at(503, 300, 300, 400), &[SCREEN], &others, 10), (-3, 0));
        assert_eq!(snap_move(at(498, 300, 300, 400), &[SCREEN], &others, 10).0.abs(), 2);
    }

    #[test]
    fn an_edge_hidden_behind_another_window_does_not_attract() {
        let front = at(0, 0, 1000, 1000);
        let behind = at(300, 300, 200, 200);
        assert_eq!(snap_move(at(505, 350, 200, 50), &[], &[front, behind], 10), (0, 0));
        assert_eq!(snap_move(at(505, 350, 200, 50), &[], &[behind, front], 10), (-5, 0));
    }

    #[test]
    fn the_visible_part_of_a_half_hidden_edge_still_attracts() {
        let front = at(400, 0, 400, 400);
        let behind = at(300, 300, 200, 400);
        assert_eq!(visible_parts((300, 700), 499, &[front]), vec![(400, 700)]);
        assert_eq!(snap_move(at(505, 500, 200, 50), &[], &[front, behind], 10), (-5, 0));
        assert_eq!(visible_parts((0, 100), 5, &[at(0, 40, 10, 20)]), vec![(0, 40), (60, 100)]);
    }

    #[test]
    fn a_screen_edge_holds_windows_inside_it_only() {
        // (a left edge rests on the second display's left border, but not on the first one's right border)
        let second = Rect::new(1920, 0, 3840, 1080);
        assert_eq!(snap_move(at(1915, 500, 400, 300), &[SCREEN, second], &[], 10), (5, 0));
        assert_eq!(snap_move(at(1915, 500, 400, 300), &[SCREEN], &[], 10), (0, 0));
    }

    #[test]
    fn displays_left_of_or_above_the_primary_have_negative_coordinates() {
        let left = Rect::new(-2560, -200, 0, 1240);
        assert_eq!(snap_move(at(-2555, -195, 400, 300), &[SCREEN, left], &[], 10), (-5, -5));
    }

    #[test]
    fn only_the_dragged_edge_of_a_resize_snaps() {
        let edges = Edges { right: true, ..Default::default() };
        assert_eq!(snap_resize(at(5, 5, 1910, 500), edges, &[SCREEN], &[], 10), Rect::new(5, 5, 1920, 505));
        let edges = Edges { left: true, bottom: true, ..Default::default() };
        assert_eq!(snap_resize(Rect::new(5, 5, 500, 1035), edges, &[SCREEN], &[], 10), Rect::new(0, 5, 500, 1040));
    }

    #[test]
    fn a_resize_never_turns_the_window_inside_out() {
        let r = at(100, 100, 6, 300);
        let edges = Edges { right: true, ..Default::default() };
        assert_eq!(snap_resize(r, edges, &[], &[at(0, 100, 100, 300)], 10), r);
    }

    #[test]
    fn a_plain_drag_is_a_move() {
        let s = at(100, 100, 400, 300);
        assert_eq!(Gesture::default().update(s, s), Gesture::Undecided);
        assert_eq!(Gesture::default().update(s, at(101, 100, 400, 300)), Gesture::Move);
        assert_eq!(Gesture::default().update(s, at(100, 99, 400, 300)), Gesture::Move);
    }

    #[test]
    fn dragging_an_arranged_window_off_its_place_is_a_move_though_its_size_changes() {
        let arranged = Rect::new(0, 0, 960, 1040);
        assert_eq!(Gesture::default().update(arranged, at(200, 0, 800, 600)), Gesture::Move);
    }

    #[test]
    fn crossing_to_another_dpi_stays_a_move() {
        let s = at(1800, 100, 400, 300);
        let g = Gesture::default().update(s, at(1900, 100, 400, 300));
        assert_eq!(g.update(s, at(1800, 100, 600, 450)), Gesture::Move);
    }

    #[test]
    fn a_resize_names_its_edges() {
        let s = at(100, 100, 400, 300);
        let left = Gesture::default().update(s, Rect::new(90, 100, 500, 400));
        assert_eq!(left, Gesture::Resize(Edges { left: true, ..Default::default() }));
        let corner = Gesture::default().update(s, Rect::new(100, 100, 510, 420));
        assert_eq!(corner, Gesture::Resize(Edges { right: true, bottom: true, ..Default::default() }));
        // back at the size it began with, it is still a resize
        assert_eq!(left.update(s, s), left);
    }
}
