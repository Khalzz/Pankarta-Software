use nalgebra::{Vector2, Vector3};

use crate::ui::color::UiColor;

use super::transform::{Transform2D, Transform3D};

/// What a line's points can be given as: a `Vector3` (a 3D line) or a
/// `Vector2` (a 2D line).
pub trait LinePoint {
    const IS_2D: bool;
    fn into_point(self) -> Vector3<f32>;
}

impl LinePoint for Vector3<f32> {
    const IS_2D: bool = false;
    fn into_point(self) -> Vector3<f32> {
        self
    }
}

impl LinePoint for Vector2<f32> {
    const IS_2D: bool = true;
    fn into_point(self) -> Vector3<f32> {
        Vector3::new(self.x, self.y, 0.0)
    }
}

/// Whether a line's point is relative to its node, or a fixed place.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LineSpace {
    /// Relative to the line's node: it moves, turns and scales with it.
    #[default]
    Local,
    /// A place in the 3D world, or on the 2D plane.
    World,
}

/// How a line turns a corner at one of its points.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LineJoin {
    /// Both edges carried on until they meet in a point. A very sharp turn
    /// (the point more than 4 widths from the inner corner) is beveled
    /// instead, so it can't shoot off.
    #[default]
    Miter,
    /// The outer corner cut flat.
    Bevel,
    /// The outer corner rounded.
    Round,
}

/// How an open line's first and last points end.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LineCap {
    /// Square, half the width past the point.
    #[default]
    Square,
    /// A half circle round the point.
    Round,
}

/// One point of a line.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Joint {
    position: Vector3<f32>,
    space: LineSpace,
    /// Its own join, instead of the line's `join`.
    join: Option<LineJoin>,
}

impl Joint {
    fn local(position: Vector3<f32>) -> Self {
        Self { position, space: LineSpace::Local, join: None }
    }
}

/// A line through its points (a polyline), the same number of pixels wide
/// however far away, turning each corner with a join and ending with caps.
/// 3D or 2D by the points it's made with:
///
///     Node::new("laser").with_property(Line::new(Vector3::zeros(), Vector3::z() * 14.0))
///     Node::new("ring").with_property(Line::path(points).closed().rounded())
///
/// See docs/shapes_and_lines.md.
#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    points: Vec<Joint>,
    is_2d: bool,
    /// The last point is joined back to the first.
    pub closed: bool,
    /// How every corner is turned, unless its point has its own (see
    /// `join_at`).
    pub join: LineJoin,
    /// How an open line starts and ends - unused when it's closed.
    pub start_cap: LineCap,
    pub end_cap: LineCap,
    /// In pixels.
    pub width: f32,
    pub color: UiColor,
    /// Added to its node's z index - 2D.
    pub z_index: i32,
    /// Its local points don't turn with its node.
    pub upright: bool,
    /// Drawn over everything, not hidden by what's in front of it - 3D.
    pub on_top: bool,
    warned: bool,
}

/// One of a line's segments - see `Line::segments`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Segment {
    pub prev: Option<usize>,
    pub from: usize,
    pub to: usize,
    pub next: Option<usize>,
}

impl Line {
    /// A white line from `start` to `end`, 2 pixels wide, with points
    /// relative to its node.
    pub fn new<P: LinePoint>(start: P, end: P) -> Self {
        Self::path([start, end])
    }

    /// A white line through `points` in order, 2 pixels wide, with points
    /// relative to its node, mitered corners and square ends.
    pub fn path<P: LinePoint>(points: impl IntoIterator<Item = P>) -> Self {
        Self {
            points: points.into_iter().map(|point| Joint::local(point.into_point())).collect(),
            is_2d: P::IS_2D,
            closed: false,
            join: LineJoin::Miter,
            start_cap: LineCap::Square,
            end_cap: LineCap::Square,
            width: 2.0,
            color: UiColor::WHITE,
            z_index: 0,
            upright: false,
            on_top: false,
            warned: false,
        }
    }

    /// One more point at the end, relative to its node.
    pub fn point<P: LinePoint>(mut self, point: P) -> Self {
        self.push_point(point);
        self
    }

    /// The last point is joined back to the first - a ring.
    pub fn closed(mut self) -> Self {
        self.closed = true;
        self
    }

    /// How every corner is turned (points with their own join keep it).
    pub fn join(mut self, join: LineJoin) -> Self {
        self.join = join;
        self
    }

    /// The corner at point `index` is turned with `join`, whatever the
    /// line's is.
    pub fn join_at(mut self, index: usize, join: LineJoin) -> Self {
        self.set_join(index, Some(join));
        self
    }

    /// Both ends.
    pub fn cap(mut self, cap: LineCap) -> Self {
        self.start_cap = cap;
        self.end_cap = cap;
        self
    }

    pub fn start_cap(mut self, cap: LineCap) -> Self {
        self.start_cap = cap;
        self
    }

    pub fn end_cap(mut self, cap: LineCap) -> Self {
        self.end_cap = cap;
        self
    }

    /// Round corners and round ends - `join(LineJoin::Round)` and
    /// `cap(LineCap::Round)`.
    pub fn rounded(self) -> Self {
        self.join(LineJoin::Round).cap(LineCap::Round)
    }

    /// Every point is a place in the world (or on the 2D plane), not
    /// relative to its node.
    pub fn world(mut self) -> Self {
        self.points.iter_mut().for_each(|joint| joint.space = LineSpace::World);
        self
    }

    /// Only the start is a place in the world.
    pub fn start_in_world(mut self) -> Self {
        if let Some(joint) = self.points.first_mut() {
            joint.space = LineSpace::World;
        }
        self
    }

    /// Only the end is a place in the world - a line from its node to a
    /// target.
    pub fn end_in_world(mut self) -> Self {
        if let Some(joint) = self.points.last_mut() {
            joint.space = LineSpace::World;
        }
        self
    }

    pub fn width(mut self, width: f32) -> Self {
        self.width = width;
        self
    }

    pub fn color(mut self, color: UiColor) -> Self {
        self.color = color;
        self
    }

    /// Drawn this many steps in front of its node's other 2D visuals.
    pub fn z_index(mut self, z_index: i32) -> Self {
        self.z_index = z_index;
        self
    }

    /// Moves with its node, but its points don't turn with it.
    pub fn upright(mut self) -> Self {
        self.upright = true;
        self
    }

    /// Seen through whatever's in front of it.
    pub fn always_on_top(mut self) -> Self {
        self.on_top = true;
        self
    }

    /// The first point - zero if it has none.
    pub fn start(&self) -> Vector3<f32> {
        self.points.first().map_or(Vector3::zeros(), |joint| joint.position)
    }

    /// The last point - zero if it has none.
    pub fn end(&self) -> Vector3<f32> {
        self.points.last().map_or(Vector3::zeros(), |joint| joint.position)
    }

    pub fn is_2d(&self) -> bool {
        self.is_2d
    }

    /// How many points it has.
    pub fn point_count(&self) -> usize {
        self.points.len()
    }

    /// The point at `index`, as it was given.
    pub fn point_at(&self, index: usize) -> Option<Vector3<f32>> {
        self.points.get(index).map(|joint| joint.position)
    }

    pub fn space(&self, index: usize) -> Option<LineSpace> {
        self.points.get(index).map(|joint| joint.space)
    }

    /// How the corner at point `index` is turned: its own join, or the
    /// line's.
    pub fn join_of(&self, index: usize) -> Option<LineJoin> {
        self.points.get(index).map(|joint| joint.join.unwrap_or(self.join))
    }

    pub fn set_start<P: LinePoint>(&mut self, point: P) {
        self.set_point(0, point);
    }

    pub fn set_end<P: LinePoint>(&mut self, point: P) {
        if let Some(last) = self.points.len().checked_sub(1) {
            self.set_point(last, point);
        }
    }

    /// Moves the point at `index` - nothing if there's none.
    pub fn set_point<P: LinePoint>(&mut self, index: usize, point: P) {
        if self.accepts::<P>("set_point") {
            if let Some(joint) = self.points.get_mut(index) {
                joint.position = point.into_point();
            }
        }
    }

    /// Adds a point at the end, relative to its node, with the line's join.
    pub fn push_point<P: LinePoint>(&mut self, point: P) {
        if self.accepts::<P>("push_point") {
            self.points.push(Joint::local(point.into_point()));
        }
    }

    /// Adds a point before `index` (at the end if it's past it), relative
    /// to its node, with the line's join.
    pub fn insert_point<P: LinePoint>(&mut self, index: usize, point: P) {
        if self.accepts::<P>("insert_point") {
            let index = index.min(self.points.len());
            self.points.insert(index, Joint::local(point.into_point()));
        }
    }

    /// Takes the point at `index` away - nothing if there's none.
    pub fn remove_point(&mut self, index: usize) {
        if index < self.points.len() {
            self.points.remove(index);
        }
    }

    /// Moves every point to `points`, in order. Each new point keeps the
    /// space and join of the one it replaces; ones past the old count are
    /// like the old last one (local with the line's join if there was none).
    pub fn set_points<P: LinePoint>(&mut self, points: impl IntoIterator<Item = P>) {
        if !self.accepts::<P>("set_points") {
            return;
        }
        let fallback = self.points.last().copied().unwrap_or(Joint::local(Vector3::zeros()));
        let old = std::mem::take(&mut self.points);
        self.points = points.into_iter().enumerate().map(|(index, point)| Joint { position: point.into_point(), ..old.get(index).copied().unwrap_or(fallback) }).collect();
    }

    pub fn set_space(&mut self, index: usize, space: LineSpace) {
        if let Some(joint) = self.points.get_mut(index) {
            joint.space = space;
        }
    }

    /// Gives the point at `index` its own join - None: the line's again.
    pub fn set_join(&mut self, index: usize, join: Option<LineJoin>) {
        if let Some(joint) = self.points.get_mut(index) {
            joint.join = join;
        }
    }

    fn accepts<P: LinePoint>(&mut self, call: &str) -> bool {
        if P::IS_2D == self.is_2d {
            return true;
        }
        if !self.warned {
            self.warned = true;
            let (made, given) = if self.is_2d { ("2D", "3D") } else { ("3D", "2D") };
            eprintln!("Line::{call}: a {given} point given to a {made} line - ignored");
        }
        false
    }

    /// Moves its points along with the world when the floating origin moves
    /// (see `WorldOrigin`) - only world points, on a 3D line.
    pub(crate) fn shift_world_points(&mut self, shift: Vector3<f32>) {
        if self.is_2d {
            return;
        }
        for joint in self.points.iter_mut().filter(|joint| joint.space == LineSpace::World) {
            joint.position += shift;
        }
    }

    /// Its segments in order, as the indices of the points they run
    /// between - the last one back to the first when it's closed (and has 3
    /// points or more) - with the point before and after each one, if it
    /// turns a corner there.
    pub(crate) fn segments(&self) -> impl Iterator<Item = Segment> + '_ {
        let count = self.points.len();
        let ring = self.closed && count >= 3;
        let closing = ring.then(|| (count - 1, 0));
        (1..count).map(|index| (index - 1, index)).chain(closing).map(move |(from, to)| Segment {
            prev: (ring || from > 0).then(|| (from + count - 1) % count),
            from,
            to,
            next: (ring || to + 1 < count).then(|| (to + 1) % count),
        })
    }

    /// Every point in the world, for a line on a node at `transform`.
    pub(crate) fn points_3d(&self, transform: &Transform3D) -> Vec<Vector3<f32>> {
        self.points.iter().map(|joint| match joint.space {
            LineSpace::World => joint.position,
            LineSpace::Local => {
                let scaled = joint.position.component_mul(&transform.scale);
                transform.position + if self.upright { scaled } else { transform.rotation * scaled }
            }
        }).collect()
    }

    /// Every point on the plane, for a line on a node at `transform`.
    pub(crate) fn points_2d(&self, transform: &Transform2D) -> Vec<Vector2<f32>> {
        self.points.iter().map(|joint| match joint.space {
            LineSpace::World => joint.position.xy(),
            LineSpace::Local => {
                let local = Transform2D { position: joint.position.xy(), ..Default::default() };
                transform.place_visual(&local, self.upright).position
            }
        }).collect()
    }
}

#[cfg(test)]
mod tests {
    use nalgebra::UnitQuaternion;

    use super::*;

    #[test]
    fn local_points_turn_with_their_node() {
        let transform = Transform3D {
            position: Vector3::new(1.0, 2.0, 3.0),
            rotation: UnitQuaternion::from_axis_angle(&Vector3::y_axis(), std::f32::consts::FRAC_PI_2),
            ..Default::default()
        };
        let [start, end] = Line::new(Vector3::zeros(), Vector3::z() * 10.0).points_3d(&transform)[..] else { panic!("two points") };
        assert!((start - transform.position).magnitude() < 1e-4);
        assert!((end - Vector3::new(11.0, 2.0, 3.0)).magnitude() < 1e-4);
    }

    #[test]
    fn world_points_ignore_their_node() {
        let transform = Transform3D { position: Vector3::new(5.0, 5.0, 5.0), ..Default::default() };
        let [start, end] = Line::new(Vector3::x(), Vector3::y()).world().points_3d(&transform)[..] else { panic!("two points") };
        assert_eq!((start, end), (Vector3::x(), Vector3::y()));
    }

    #[test]
    fn a_line_can_start_at_its_node_and_end_in_the_world() {
        let transform = Transform3D { position: Vector3::new(5.0, 0.0, 0.0), ..Default::default() };
        let [start, end] = Line::new(Vector3::zeros(), Vector3::new(-3.0, 1.0, 0.0)).end_in_world().points_3d(&transform)[..] else { panic!("two points") };
        assert_eq!((start, end), (Vector3::new(5.0, 0.0, 0.0), Vector3::new(-3.0, 1.0, 0.0)));
    }

    #[test]
    fn a_2d_line_scales_with_its_node_and_upright_ignores_its_turn() {
        let transform = Transform2D { position: Vector2::new(100.0, 50.0), rotation: std::f32::consts::FRAC_PI_2, scale: Vector2::new(2.0, 2.0), z_index: 0 };
        let line = Line::new(Vector2::zeros(), Vector2::new(10.0, 0.0));
        // A quarter turn clockwise (y down): +x becomes +y.
        assert!((line.points_2d(&transform)[1] - Vector2::new(100.0, 70.0)).magnitude() < 1e-4);
        assert!((line.clone().upright().points_2d(&transform)[1] - Vector2::new(120.0, 50.0)).magnitude() < 1e-4);
    }

    #[test]
    fn a_point_of_the_other_kind_is_ignored() {
        let mut line = Line::new(Vector2::zeros(), Vector2::new(1.0, 0.0));
        line.set_end(Vector3::new(9.0, 9.0, 9.0));
        assert_eq!(line.end(), Vector3::new(1.0, 0.0, 0.0));
        line.set_end(Vector2::new(3.0, 4.0));
        assert_eq!(line.end(), Vector3::new(3.0, 4.0, 0.0));
    }

    #[test]
    fn a_path_has_a_segment_between_each_pair_and_closes_back() {
        let ends = |line: &Line| line.segments().map(|s| (s.from, s.to)).collect::<Vec<_>>();
        let square = [Vector2::new(0.0, 0.0), Vector2::new(1.0, 0.0), Vector2::new(1.0, 1.0), Vector2::new(0.0, 1.0)];
        let open = Line::path(square);
        assert_eq!(ends(&open), vec![(0, 1), (1, 2), (2, 3)]);
        assert_eq!(ends(&open.clone().closed()), vec![(0, 1), (1, 2), (2, 3), (3, 0)]);
        // Two points closed would only go back over itself.
        assert_eq!(Line::new(Vector2::zeros(), Vector2::x()).closed().segments().count(), 1);
        assert_eq!(Line::path(Vec::<Vector2<f32>>::new()).segments().count(), 0);
    }

    #[test]
    fn each_segment_knows_its_neighbours_only_where_it_turns_a_corner() {
        let square = [Vector2::new(0.0, 0.0), Vector2::new(1.0, 0.0), Vector2::new(1.0, 1.0), Vector2::new(0.0, 1.0)];
        let around = |line: &Line| line.segments().map(|s| (s.prev, s.next)).collect::<Vec<_>>();
        // Open: the first has no point before it, the last none after.
        assert_eq!(around(&Line::path(square)), vec![(None, Some(2)), (Some(0), Some(3)), (Some(1), None)]);
        // Closed: every point is a corner, the closing one too.
        assert_eq!(around(&Line::path(square).closed()), vec![(Some(3), Some(2)), (Some(0), Some(3)), (Some(1), Some(0)), (Some(2), Some(1))]);
        assert_eq!(around(&Line::new(Vector2::zeros(), Vector2::x())), vec![(None, None)]);
    }

    #[test]
    fn points_can_be_added_moved_and_given_their_own_join() {
        let mut line = Line::new(Vector2::zeros(), Vector2::new(10.0, 0.0)).point(Vector2::new(10.0, 10.0)).join(LineJoin::Bevel).join_at(1, LineJoin::Round);
        assert_eq!(line.point_count(), 3);
        assert_eq!((line.join_of(0), line.join_of(1), line.join_of(2)), (Some(LineJoin::Bevel), Some(LineJoin::Round), Some(LineJoin::Bevel)));
        line.insert_point(1, Vector2::new(5.0, -5.0));
        assert_eq!(line.point_at(1), Some(Vector3::new(5.0, -5.0, 0.0)));
        assert_eq!(line.join_of(2), Some(LineJoin::Round), "a point's join stays with it");
        line.remove_point(1);
        line.set_point(2, Vector2::new(0.0, 10.0));
        assert_eq!(line.end(), Vector3::new(0.0, 10.0, 0.0));
        line.set_join(1, None);
        assert_eq!(line.join_of(1), Some(LineJoin::Bevel), "back to the line's");
        let rounded = line.rounded();
        assert_eq!((rounded.join, rounded.start_cap, rounded.end_cap), (LineJoin::Round, LineCap::Round, LineCap::Round));
    }

    #[test]
    fn set_points_keeps_each_points_space_and_join() {
        let mut line = Line::new(Vector2::zeros(), Vector2::x()).end_in_world().join_at(1, LineJoin::Round);
        line.set_points([Vector2::new(1.0, 1.0), Vector2::new(2.0, 2.0), Vector2::new(3.0, 3.0)]);
        assert_eq!(line.point_count(), 3);
        assert_eq!((line.space(0), line.space(1)), (Some(LineSpace::Local), Some(LineSpace::World)));
        assert_eq!(line.join_of(1), Some(LineJoin::Round));
        // Past the old count: like the old last point.
        assert_eq!(line.space(2), Some(LineSpace::World));
        assert_eq!(line.join_of(2), Some(LineJoin::Round));
    }
}
