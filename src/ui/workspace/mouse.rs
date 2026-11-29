use std::f64::consts::{PI, TAU};

use gpui::{
    Context, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    ScrollWheelEvent, Window, px,
};

use super::{Drag, FinishShape, Layer, Pending, SegTool, ShapeTool, Workspace};
use crate::geom::path::{Arc, travel_heading};
use crate::geom::shape::is_convex;
use crate::geom::snap::{self, Snap};
use crate::geom::{Path, Pose, Segment, SegmentKind, Shape, Vec2, vec2};
use crate::model::{Obstacle, Region, RegionColor};
use crate::ui::canvas::{self, HIT_RADIUS, Handle, Preview, Selection, ShapeHandle, Xform};
use crate::ui::dock::Side;
use crate::ui::fields::Unit;

const ANGLE_SNAP: f64 = PI / 12.;
/// How close (screen px) the pointer must be to a region point or edge (measuring).
const REGION_CAPTURE_PX: f64 = 10.;
/// How close (screen px, along the edge) the robot must be to centred on the
/// edge it's against to snap there: much less than the edge reach, so it only
/// takes when aimed for.
pub(super) const CENTER_CAPTURE_PX: f64 = 8.;
/// How close (screen px) the robot must come to touching a region to snap against it.
const ROBOT_CAPTURE_PX: f64 = 20.;

/// The robot snapped flat against region `region`: its centre and heading.
pub(super) struct Flush {
    pub point: Vec2,
    pub heading: f64,
    pub region: usize,
    /// Centred on the edge it's against: that edge's midpoint.
    pub edge_mid: Option<Vec2>,
}

fn snap_angle(a: f64) -> f64 {
    (a / ANGLE_SNAP).round() * ANGLE_SNAP
}

impl Workspace {
    /// Grid snap (Alt disables).
    fn snap_point(&self, p: Vec2, m: &Modifiers) -> Vec2 {
        if self.snap <= 0. || m.alt {
            return p;
        }
        vec2(
            (p.x / self.snap).round() * self.snap,
            (p.y / self.snap).round() * self.snap,
        )
    }

    /// Regions and obstacles that can be snapped to (snapping on, hidden or
    /// not: hiding only declutters the table), numbered regions first, then
    /// obstacles (see [`Self::snap_target`]).
    fn snap_targets(&self) -> Vec<(usize, &Shape)> {
        let map = &self.doc.map;
        let regions = map.regions.iter().map(|r| (!r.snap, &r.shape));
        let obstacles = map.obstacles.iter().map(|o| (!o.snap, &o.shape));
        regions
            .chain(obstacles)
            .enumerate()
            .filter(|(_, (off, _))| !off)
            .map(|(i, (_, s))| (i, s))
            .collect()
    }

    /// The shape of snap target `i` (numbered as in [`Self::snap_targets`]).
    pub(super) fn snap_target(&self, i: usize) -> Option<&Shape> {
        let map = &self.doc.map;
        match map.regions.get(i) {
            Some(r) => Some(&r.shape),
            None => map.obstacles.get(i - map.regions.len()).map(|o| &o.shape),
        }
    }

    fn region_snap_active(&self, m: &Modifiers) -> bool {
        self.region_snap && !m.alt && self.view.zoom > 0.
    }

    /// Measurement snap: a region's own corners, edge midpoints and centre,
    /// or its edges, when the pointer is within the capture distance.
    pub(super) fn region_snap(&self, world: Vec2, m: &Modifiers) -> Option<Snap> {
        if !self.region_snap_active(m) {
            return None;
        }
        snap::snap(
            world,
            &self.snap_targets(),
            0.,
            REGION_CAPTURE_PX / self.view.zoom,
        )
    }

    /// Region snap if it applies, otherwise grid snap.
    fn snap_to_regions(&self, world: Vec2, m: &Modifiers) -> Vec2 {
        self.region_snap(world, m)
            .map_or_else(|| self.snap_point(world, m), |s| s.point)
    }

    /// Waypoint snap: the robot flat against a region's edge (see
    /// [`Self::robot_snap_flush`]), centred on that edge when aimed for.
    pub(super) fn waypoint_snap(
        &self,
        world: Vec2,
        m: &Modifiers,
        heading_at: impl Fn(Vec2) -> f64,
    ) -> Option<Flush> {
        self.robot_snap_flush(world, m, heading_at)
    }

    /// Waypoint snap: if the robot, turned by the smallest angle that lays one
    /// of its sides flat against a region's nearest edge, comes within the
    /// capture distance of touching that region (with the gap), returns its
    /// centre and heading there. `heading_at` gives the arrival heading for a
    /// position.
    pub(super) fn robot_snap_flush(
        &self,
        world: Vec2,
        m: &Modifiers,
        heading_at: impl Fn(Vec2) -> f64,
    ) -> Option<Flush> {
        if !self.region_snap_active(m) {
            return None;
        }
        let capture = ROBOT_CAPTURE_PX / self.view.zoom;
        let gap = self.region_snap_margin;
        let body = |theta: f64| {
            self.doc
                .robot
                .corners(Pose {
                    x: 0.,
                    y: 0.,
                    theta,
                })
                .to_vec()
        };
        let side = self.snap_side as f64 * std::f64::consts::FRAC_PI_2;
        let flush_at = |shape: &Shape, p: Vec2| {
            Some(snap::flush_heading(snap::nearest_edge_normal(shape, p)?, heading_at(p)) + side)
        };

        // The closest region whose flush pose is within reach.
        let (region, shape, mut point) = self
            .snap_targets()
            .into_iter()
            .filter_map(|(i, shape)| {
                let only = [(i, shape)];
                let s =
                    snap::snap_robot(world, &body(flush_at(shape, world)?), &only, gap, capture)?;
                Some((i, shape, s.point))
            })
            .min_by(|a, b| a.2.distance(world).total_cmp(&b.2.distance(world)))?;

        // Snapping moves the point, which changes the arrival and so the
        // flush heading, which moves the contact: settle against that region
        // without the capture limit (the contact may move just out of reach).
        let only = [(region, shape)];
        let mut heading = flush_at(shape, point)?;
        for _ in 0..12 {
            heading = flush_at(shape, point)?;
            let next = snap::snap_robot(world, &body(heading), &only, gap, f64::INFINITY)?.point;
            let settled = next.distance(point) < 1e-3;
            point = next;
            if settled {
                break;
            }
        }
        // A weak pull towards the middle of the edge the robot is against:
        // only within a small reach, so it centres when aimed for and slides
        // freely along the edge otherwise. Flush means the robot's face is
        // parallel to the edge, so sliding along it keeps it touching.
        let mut edge_mid = None;
        if let Some((a, b)) = snap::nearest_edge(shape, point) {
            let mid = a.lerp(b, 0.5);
            let along = (b - a).normalized();
            let offset = (point - mid).dot(along);
            if offset.abs() <= CENTER_CAPTURE_PX / self.view.zoom {
                point -= along * offset;
                edge_mid = Some(mid);
            }
        }
        Some(Flush {
            point,
            heading,
            region,
            edge_mid,
        })
    }

    /// Up/Down while snapped: turn the next (or previous) side to the region.
    /// A dragged waypoint follows at once; a new one shows in the preview.
    pub(super) fn turn_snap_side(&mut self, step: i32, cx: &mut Context<Self>) {
        if self.snap_hint().is_none_or(|h| h.footprint.is_none()) {
            return;
        }
        self.snap_side = (self.snap_side + step).rem_euclid(4);
        if let (
            Drag::Handle {
                path,
                handle,
                inserted,
            },
            Some(hover),
        ) = (&self.drag, self.hover)
        {
            let (path, handle, inserted) = (*path, *handle, *inserted);
            let m = self.modifiers;
            let inserted = self.drag_handle(path, handle, hover, &m, inserted);
            self.drag = Drag::Handle {
                path,
                handle,
                inserted,
            };
            self.refresh(cx);
        }
        cx.notify();
    }

    /// Adds the turn in place that brings the end of `path` to `heading`.
    fn align(path: &mut Path, heading: Option<f64>) {
        if let Some(h) = heading {
            let turn = crate::geom::vec::wrap_angle(h - path.end_pose().theta);
            if turn.abs() > 1e-3 {
                path.segments.push(Segment::turn(turn, 0., false));
            }
        }
    }

    /// Heading the robot would have at `p` if the next waypoint went there.
    pub(super) fn arrival_heading(&self, p: Vec2) -> f64 {
        let Some(path) = self.active() else { return 0. };
        let mut next = Path::new("", path.end_pose());
        self.append(&mut next, p);
        next.end_pose().theta
    }

    /// Heading at waypoint `index` of path `pi` if it were moved to `p`.
    pub(super) fn dragged_heading(&self, pi: usize, index: usize, p: Vec2) -> f64 {
        let mut path = self.doc.paths[pi].clone();
        match index {
            0 => path.start.set_pos(p),
            i => match &mut path.segments[i - 1].kind {
                SegmentKind::Straight { to } => *to = p,
                SegmentKind::Hermite { to, .. } => to.set_pos(p),
                SegmentKind::Turn { .. } => {}
            },
        }
        path.fix_auto_turns();
        path.poses()[index].theta
    }

    /// Where the waypoint tool would place a point, and the heading to turn
    /// to there when the robot snapped flat against a region. Shift snaps the
    /// direction from the current end to 15° steps; otherwise region or grid snap.
    fn waypoint_target(&self, world: Vec2, m: &Modifiers) -> (Vec2, Option<f64>) {
        if m.shift
            && let Some(path) = self.active()
        {
            let end = path.end_pose().pos();
            let d = world - end;
            return (
                end + Vec2::from_angle(snap_angle(d.angle())) * d.length(),
                None,
            );
        }
        // A turn in place doesn't move the robot, so there's nothing to snap.
        if self.seg_tool != SegTool::TurnInPlace
            && let Some(flush) = self.waypoint_snap(world, m, |p| self.arrival_heading(p))
        {
            return (flush.point, Some(flush.heading));
        }
        (self.snap_point(world, m), None)
    }

    /// End of a measurement: Shift keeps it horizontal, vertical or diagonal
    /// (45° steps) by projecting the pointer onto the nearest such line;
    /// otherwise region or grid snap.
    fn measure_end(&self, from: Vec2, world: Vec2, m: &Modifiers) -> Vec2 {
        if !m.shift {
            return self.snap_to_regions(world, m);
        }
        let d = world - from;
        let step = PI / 4.;
        let dir = Vec2::from_angle((d.angle() / step).round() * step);
        from + dir * d.dot(dir)
    }

    fn append(&self, path: &mut Path, target: Vec2) {
        match self.seg_tool {
            SegTool::Straight => path.push_straight(target, self.reverse, self.auto_turn),
            SegTool::TurnInPlace => path.push_turn_towards(target, self.reverse),
            SegTool::TurnArc => path.push_arc_through(target, self.reverse),
            SegTool::Hermite => path.push_hermite(target, self.reverse),
        }
    }

    pub(super) fn canvas_mouse_down(
        &mut self,
        e: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.canvas_focus);
        self.status = None;
        let Some(x) = self.xform() else { return };
        let mouse = canvas::to_vec(e.position);
        let world = x.to_world(mouse);

        if matches!(e.button, MouseButton::Middle | MouseButton::Right) {
            self.drag = Drag::Pan { last: mouse };
            return;
        }
        if e.button != MouseButton::Left {
            return;
        }
        // A finished measurement stays on screen until the next click; one in
        // progress waits for its second click.
        if self.pending != Some(Pending::Measure) {
            self.measure = None;
        }

        // Handles of the selected obstacle or region come first.
        if self.pending.is_none()
            && !self.is_hidden(self.selection)
            && let Some(shape) = self.selected_shape().cloned()
            && let Some(handle) = canvas::hit_shape_handle(&shape, &x, mouse)
        {
            let angle = (world - shape.center()).angle();
            self.begin_drag_edit();
            self.drag = Drag::ShapeHandle {
                handle,
                start: shape,
                angle,
            };
            cx.notify();
            return;
        }

        // Handles on the active path win unless a shape or measurement is armed.
        if matches!(self.pending, None | Some(Pending::DrawPath))
            && let Some(ai) = self.active_path
            && !self.doc.paths[ai].hidden
            && let Some(h) = canvas::hit_handle(&self.doc.paths[ai], &x, mouse)
        {
            self.selection = Selection::Waypoint {
                path: ai,
                index: canvas::handle_waypoint(h),
            };
            self.begin_drag_edit();
            self.drag = Drag::Handle {
                path: ai,
                handle: h,
                inserted: false,
            };
            cx.notify();
            return;
        }

        match self.pending {
            None => self.select_at(world, mouse, &x),
            // The first click of a double-click already added the last waypoint.
            Some(Pending::DrawPath) if e.click_count >= 2 => self.pending = None,
            Some(Pending::DrawPath) => self.place_waypoint(world, &e.modifiers),
            Some(Pending::Shape { kind, .. }) => {
                let p = self.snap_point(world, &e.modifiers);
                match kind {
                    ShapeTool::Polygon => self.polygon_click(p, mouse, e.click_count, &x),
                    _ => {
                        self.drag = Drag::Create {
                            start: p,
                            current: p,
                        }
                    }
                }
            }
            // Click, then click (or drag and release).
            Some(Pending::Measure) => match self.measure {
                Some((from, _)) => {
                    self.measure = Some((from, self.measure_end(from, world, &e.modifiers)));
                    self.pending = None;
                }
                None => {
                    let p = self.snap_to_regions(world, &e.modifiers);
                    self.measure = Some((p, p));
                    self.drag = Drag::Measure;
                }
            },
        }
        self.refresh(cx);
    }

    fn select_at(&mut self, world: Vec2, mouse: Vec2, x: &Xform) {
        // Waypoints of other paths, then any path line.
        for (i, path) in self.doc.paths.iter().enumerate().filter(|(_, p)| !p.hidden) {
            if let Some(h) = canvas::hit_handle(path, x, mouse)
                && matches!(h, Handle::Pose(_) | Handle::ArcEnd(_))
            {
                self.active_path = Some(i);
                self.selection = Selection::Waypoint {
                    path: i,
                    index: canvas::handle_waypoint(h),
                };
                return;
            }
        }
        let hidden: Vec<bool> = self.doc.paths.iter().map(|p| p.hidden).collect();
        let samples = &self.ensure_analysis().samples;
        let near = samples
            .iter()
            .enumerate()
            .filter(|&(i, _)| !hidden[i])
            .map(|(i, s)| (i, canvas::path_distance(s, x, mouse)))
            .filter(|&(_, d)| d < 6.)
            .min_by(|a, b| a.1.total_cmp(&b.1));
        if let Some((i, _)) = near {
            self.active_path = Some(i);
            self.selection = Selection::Path(i);
            return;
        }

        let picked = if let Some(i) = self
            .doc
            .map
            .obstacles
            .iter()
            .rposition(|o| !o.hidden && o.shape.contains(world))
        {
            Selection::Obstacle(i)
        } else if let Some(i) = self
            .doc
            .map
            .regions
            .iter()
            .rposition(|r| !r.hidden && r.shape.contains(world))
        {
            Selection::Region(i)
        } else {
            Selection::None
        };
        self.selection = picked;
        if picked != Selection::None {
            self.begin_drag_edit();
            self.drag = Drag::Object {
                last: self.snap_point(world, &self.modifiers),
            };
        }
    }

    fn place_waypoint(&mut self, world: Vec2, m: &Modifiers) {
        let (target, flush) = self.waypoint_target(world, m);
        let before = self.doc.clone();
        match self.active_path {
            None => {
                let n = self.doc.paths.len() + 1;
                self.doc.paths.push(Path::new(
                    format!("Path {n}"),
                    Pose::new(target, flush.unwrap_or(0.)),
                ));
                let i = self.doc.paths.len() - 1;
                self.active_path = Some(i);
                self.selection = Selection::Waypoint { path: i, index: 0 };
            }
            Some(ai) => {
                let mut path = self.doc.paths[ai].clone();
                self.append(&mut path, target);
                Self::align(&mut path, flush);
                let index = path.segments.len();
                self.doc.paths[ai] = path;
                self.selection = Selection::Waypoint { path: ai, index };
            }
        }
        if self.doc != before {
            self.history.push(before);
            self.dirty = true;
        }
        self.snap_side = 0;
    }

    fn polygon_click(&mut self, p: Vec2, mouse: Vec2, clicks: usize, x: &Xform) {
        let closes = self.polygon.len() >= 3
            && (clicks >= 2 || x.to_screen(self.polygon[0]).distance(mouse) <= HIT_RADIUS);
        if closes {
            self.finish_polygon();
            self.pending = None;
        } else if self.polygon.last() != Some(&p) {
            self.polygon.push(p);
        }
    }

    pub(super) fn finish_shape(&mut self, _: &FinishShape, _: &mut Window, cx: &mut Context<Self>) {
        self.finish_pending(cx);
    }

    pub(super) fn finish_polygon(&mut self) {
        let points = std::mem::take(&mut self.polygon);
        if points.len() < 3 {
            return;
        }
        if !is_convex(&points) {
            self.set_status("Polygon must be convex — split it into convex parts", true);
            return;
        }
        self.add_shape(Shape::Polygon { points });
    }

    /// Colour for the next region: cycles through the palette.
    fn next_region_color(&self) -> RegionColor {
        RegionColor::ALL[self.doc.map.regions.len() % RegionColor::ALL.len()]
    }

    fn pending_layer(&self) -> Option<Layer> {
        match self.pending {
            Some(Pending::Shape { layer, .. }) => Some(layer),
            _ => None,
        }
    }

    fn add_shape(&mut self, shape: Shape) {
        let before = self.doc.clone();
        let color = self.next_region_color();
        let region = self.pending_layer() == Some(Layer::Region);
        let map = &mut self.doc.map;
        if region {
            let n = map.regions.len() + 1;
            map.regions.push(Region {
                name: format!("Region {n}"),
                color,
                shape,
                hidden: false,
                snap: true,
            });
            self.selection = Selection::Region(map.regions.len() - 1);
        } else {
            let n = map.obstacles.len() + 1;
            map.obstacles.push(Obstacle {
                name: format!("Obstacle {n}"),
                shape,
                hidden: false,
                snap: true,
            });
            self.selection = Selection::Obstacle(map.obstacles.len() - 1);
        }
        self.history.push(before);
        self.dirty = true;
    }

    fn created_shape(&self, start: Vec2, current: Vec2) -> Option<Shape> {
        let Some(Pending::Shape { kind, .. }) = self.pending else {
            return None;
        };
        match kind {
            ShapeTool::Rect => {
                let mut d = current - start;
                // Shift makes a square with the larger side.
                if self.modifiers.shift {
                    let side = d.x.abs().max(d.y.abs());
                    d = vec2(side.copysign(d.x), side.copysign(d.y));
                }
                (d.x.abs() > 1. && d.y.abs() > 1.)
                    .then(|| Shape::rect_from_corners(start, start + d))
            }
            ShapeTool::Circle => {
                let r = start.distance(current);
                (r > 1.).then_some(Shape::Circle {
                    center: start,
                    radius: r,
                })
            }
            ShapeTool::Polygon => None,
        }
    }

    pub(super) fn mouse_move(
        &mut self,
        e: &MouseMoveEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.modifiers = e.modifiers;
        let mouse = canvas::to_vec(e.position);
        let x = self.xform();
        let over_canvas = self
            .canvas_bounds
            .get()
            .is_some_and(|b| b.contains(&e.position));
        self.hover = x.filter(|_| over_canvas).map(|x| x.to_world(mouse));

        // Released outside the window: finish whatever was going on.
        if e.pressed_button.is_none() && !matches!(self.drag, Drag::None) {
            self.finish_drag(cx);
            cx.notify();
            return;
        }

        match self.drag {
            // Between the two clicks of a measurement the end follows the pointer.
            Drag::None => {
                if self.pending == Some(Pending::Measure)
                    && let (Some(x), Some((from, _))) = (x, self.measure)
                {
                    self.measure = Some((
                        from,
                        self.measure_end(from, x.to_world(mouse), &e.modifiers),
                    ));
                }
            }
            Drag::Pan { last } => {
                self.view.pan += mouse - last;
                self.auto_fit = false;
                self.drag = Drag::Pan { last: mouse };
            }
            Drag::Handle {
                path,
                handle,
                inserted,
            } => {
                if let Some(x) = x {
                    let inserted =
                        self.drag_handle(path, handle, x.to_world(mouse), &e.modifiers, inserted);
                    self.drag = Drag::Handle {
                        path,
                        handle,
                        inserted,
                    };
                    self.refresh(cx);
                }
            }
            Drag::Object { last } => {
                if let Some(x) = x {
                    let p = self.snap_point(x.to_world(mouse), &e.modifiers);
                    let d = p - last;
                    if d != Vec2::ZERO {
                        match self.selection {
                            Selection::Obstacle(i) => self.doc.map.obstacles[i].shape.translate(d),
                            Selection::Region(i) => self.doc.map.regions[i].shape.translate(d),
                            _ => {}
                        }
                        self.drag = Drag::Object { last: p };
                        self.refresh(cx);
                    }
                }
            }
            Drag::ShapeHandle {
                handle,
                ref start,
                angle,
            } => {
                if let Some(x) = x {
                    let start = start.clone();
                    let world = x.to_world(mouse);
                    if let Some(shape) = self.reshaped(&start, handle, angle, world, &e.modifiers)
                        && let Some(target) = self.selected_shape_mut()
                    {
                        *target = shape;
                        self.refresh(cx);
                    }
                }
            }
            Drag::Create { start, .. } => {
                if let Some(x) = x {
                    let current = self.snap_point(x.to_world(mouse), &e.modifiers);
                    self.drag = Drag::Create { start, current };
                }
            }
            Drag::Measure => {
                if let (Some(x), Some((from, _))) = (x, self.measure) {
                    self.measure = Some((
                        from,
                        self.measure_end(from, x.to_world(mouse), &e.modifiers),
                    ));
                }
            }
            Drag::DockWidth {
                side,
                start_x,
                start,
            } => {
                let dx = (mouse.x - start_x) as f32;
                self.layout.set_width(
                    side,
                    if side == Side::Left {
                        start + dx
                    } else {
                        start - dx
                    },
                );
            }
            Drag::DockSplit {
                side,
                index,
                start_y,
                start,
            } => {
                let height = self
                    .canvas_bounds
                    .get()
                    .map_or(600., |b| f32::from(b.size.height));
                self.layout.resize_split(
                    side,
                    index,
                    start,
                    (mouse.y - start_y) as f32 / height.max(1.),
                );
            }
            Drag::Scrub {
                field,
                start_x,
                start,
            } => {
                let mut k = field.step();
                if e.modifiers.shift {
                    k *= 10.;
                }
                if e.modifiers.alt {
                    k /= 10.;
                }
                let v = start + ((mouse.x - start_x) / 2.).round() * k;
                self.set_number(field, v);
                self.refresh(cx);
            }
        }
        cx.notify();
    }

    pub(super) fn mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.finish_drag(cx);
        cx.notify();
    }

    fn finish_drag(&mut self, cx: &mut Context<Self>) {
        match std::mem::replace(&mut self.drag, Drag::None) {
            Drag::Create { start, current } => {
                if let Some(shape) = self.created_shape(start, current) {
                    self.add_shape(shape);
                    self.pending = None;
                    self.refresh(cx);
                }
            }
            // Released after dragging: done. Released in place: wait for the
            // second click.
            Drag::Measure => {
                let dragged = match (self.measure, self.xform()) {
                    (Some((a, b)), Some(x)) => x.to_screen(a).distance(x.to_screen(b)) > 4.,
                    _ => false,
                };
                if dragged {
                    self.pending = None;
                }
            }
            Drag::Handle { .. }
            | Drag::Object { .. }
            | Drag::ShapeHandle { .. }
            | Drag::Scrub { .. } => {
                self.snap_side = 0;
                self.end_drag_edit();
            }
            Drag::DockWidth { .. } | Drag::DockSplit { .. } => self.layout.save(),
            Drag::None | Drag::Pan { .. } => {}
        }
    }

    pub(super) fn start_scrub(&mut self, field: crate::ui::fields::Field, x: f64) {
        if field.unit() == Unit::Text {
            return;
        }
        if let Some(start) = self.number(field) {
            self.begin_drag_edit();
            self.drag = Drag::Scrub {
                field,
                start_x: x,
                start,
            };
        }
    }

    pub(super) fn scroll(&mut self, e: &ScrollWheelEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(b) = self.canvas_bounds.get() else {
            return;
        };
        let dy = f32::from(e.delta.pixel_delta(px(20.)).y) as f64;
        if dy == 0. {
            return;
        }
        let at = canvas::to_vec(e.position) - canvas::to_vec(b.origin);
        self.view.zoom_at((dy * 0.004).exp(), at);
        self.auto_fit = false;
        cx.notify();
    }

    /// `start` with one of its handles dragged to `world`, or `None` when the
    /// result isn't allowed (a concave polygon).
    fn reshaped(
        &self,
        start: &Shape,
        handle: ShapeHandle,
        angle0: f64,
        world: Vec2,
        m: &Modifiers,
    ) -> Option<Shape> {
        let center = start.center();
        let rotation_delta = || {
            let a = (world - center).angle() - angle0;
            if m.shift { snap_angle(a) } else { a }
        };
        let mut shape = start.clone();
        match (&mut shape, handle) {
            (
                Shape::Rect {
                    center,
                    size,
                    rotation,
                },
                ShapeHandle::Corner(i),
            ) => {
                // Work in the rectangle's frame; the opposite corner stays put.
                let corners = crate::geom::shape::rect_corners(*center, *size, *rotation);
                let fixed = corners[(i + 2) % 4].sub_rotated(*center, *rotation);
                let mut moved = self.snap_point(world, m).sub_rotated(*center, *rotation);
                if m.shift {
                    let d = moved - fixed;
                    let side = d.x.abs().max(d.y.abs());
                    moved = fixed + vec2(side.copysign(d.x), side.copysign(d.y));
                }
                let d = moved - fixed;
                *size = vec2(d.x.abs().max(1.), d.y.abs().max(1.));
                *center += fixed.lerp(moved, 0.5).rotated(*rotation);
            }
            (Shape::Rect { rotation, .. }, ShapeHandle::Rotate) => {
                let Shape::Rect { rotation: r0, .. } = start else {
                    return None;
                };
                let mut r = crate::geom::vec::wrap_angle(r0 + rotation_delta());
                if m.shift {
                    r = snap_angle(r);
                }
                *rotation = r;
            }
            (Shape::Circle { center, radius }, ShapeHandle::Radius) => {
                let mut r = world.distance(*center);
                if self.snap > 0. && !m.alt {
                    r = (r / self.snap).round() * self.snap;
                }
                *radius = r.max(1.);
            }
            (Shape::Polygon { points }, ShapeHandle::Vertex(i)) => {
                points[i] = self.snap_point(world, m);
                if !is_convex(points) {
                    return None;
                }
            }
            (Shape::Polygon { points }, ShapeHandle::Rotate) => {
                let a = rotation_delta();
                points
                    .iter_mut()
                    .for_each(|p| *p = center + (*p - center).rotated(a));
            }
            _ => return None,
        }
        Some(shape)
    }

    /// Drags handle `h`; returns whether a lining-up turn after the dragged
    /// waypoint is now inserted (`inserted`: whether it was before).
    fn drag_handle(
        &mut self,
        ai: usize,
        h: Handle,
        world: Vec2,
        m: &Modifiers,
        inserted: bool,
    ) -> bool {
        let flush = match h {
            Handle::Pose(i) => self.waypoint_snap(world, m, |p| self.dragged_heading(ai, i, p)),
            _ => None,
        };
        let snapped = flush
            .as_ref()
            .map_or_else(|| self.snap_point(world, m), |f| f.point);
        let start_theta = self
            .drag_snapshot
            .as_ref()
            .and_then(|d| d.paths.get(ai))
            .map(|p| p.start.theta);
        let inserted = match h {
            Handle::Pose(i) => self.line_up(
                ai,
                i,
                snapped,
                flush.map(|f| f.heading),
                start_theta,
                inserted,
            ),
            _ => inserted,
        };
        if matches!(h, Handle::Pose(_)) {
            return inserted;
        }
        let path = &mut self.doc.paths[ai];
        let poses = path.poses();
        // Body heading from a rotation knob dragged to `world` around `at`.
        let heading = |at: Vec2| {
            let a = (world - at).angle() - canvas::HEADING_KNOB_ANGLE;
            if m.shift { snap_angle(a) } else { a }
        };
        match h {
            Handle::Pose(_) => {}
            Handle::StartHeading => {
                path.start.theta = heading(path.start.pos());
            }
            Handle::TurnKnob(s) => {
                let from = poses[s];
                if let SegmentKind::Turn { angle, auto, .. } = &mut path.segments[s].kind {
                    let target = heading(from.pos());
                    *angle = crate::geom::vec::wrap_angle(target - from.theta);
                    *auto = false;
                }
            }
            Handle::ArcEnd(s) => {
                let reverse = path.segments[s].reverse;
                if let SegmentKind::Turn { angle, radius, .. } = &mut path.segments[s].kind {
                    let arc = Arc::new(poses[s], *angle, *radius, reverse);
                    let v0 = poses[s].pos() - arc.center;
                    let v1 = world - arc.center;
                    let delta = v0.cross(v1).atan2(v0.dot(v1));
                    let mut a = if *angle >= 0. {
                        delta.rem_euclid(TAU)
                    } else {
                        -(-delta).rem_euclid(TAU)
                    };
                    if m.shift {
                        a = snap_angle(a);
                    }
                    if a.abs() > 1e-3 {
                        *angle = a;
                    }
                }
            }
            Handle::ArcRadius(s) => {
                if let SegmentKind::Turn { angle, radius, .. } = &mut path.segments[s].kind {
                    let q = (*angle).abs() / 4.;
                    if q.sin() > 1e-3 {
                        let mut r = world.distance(poses[s].pos()) / (2. * q.sin());
                        if self.snap > 0. && !m.alt {
                            r = (r / self.snap).round().max(1.) * self.snap;
                        }
                        *radius = r.max(1.);
                    }
                }
            }
            Handle::Tangent0(s) => {
                let reverse = path.segments[s].reverse;
                if let SegmentKind::Hermite { t0, .. } = &mut path.segments[s].kind {
                    let dir = Vec2::from_angle(travel_heading(poses[s].theta, reverse));
                    *t0 = ((world - poses[s].pos()).dot(dir) * 3.).max(0.);
                }
            }
            Handle::Tangent1(s) => {
                let reverse = path.segments[s].reverse;
                if let SegmentKind::Hermite { to, t1, .. } = &mut path.segments[s].kind {
                    let dir = Vec2::from_angle(travel_heading(to.theta, reverse));
                    *t1 = ((to.pos() - world).dot(dir) * 3.).max(0.);
                }
            }
            Handle::EndHeading(s) => {
                if let SegmentKind::Hermite { to, .. } = &mut path.segments[s].kind {
                    to.theta = heading(to.pos());
                }
            }
        }
        inserted
    }

    /// Moves waypoint `i` of path `ai` to `pos`. With `heading` (snapped flat
    /// against a region) the robot turns to it there: the start pose takes it
    /// directly; later waypoints get a turn in place right after them, reusing
    /// one that's there or inserting one. Unsnapping removes an inserted turn
    /// and restores the start's heading (`start_theta`, from before the drag).
    fn line_up(
        &mut self,
        ai: usize,
        i: usize,
        pos: Vec2,
        heading: Option<f64>,
        start_theta: Option<f64>,
        mut inserted: bool,
    ) -> bool {
        let path = &mut self.doc.paths[ai];
        if i == 0 {
            path.start.set_pos(pos);
            if let Some(theta) = heading.or(start_theta) {
                path.start.theta = theta;
            }
            return inserted;
        }
        match &mut path.segments[i - 1].kind {
            SegmentKind::Straight { to } => *to = pos,
            SegmentKind::Hermite { to, .. } => to.set_pos(pos),
            SegmentKind::Turn { .. } => {}
        }
        path.fix_auto_turns();
        let here = path.poses()[i].theta;
        let next_turn = path
            .segments
            .get_mut(i)
            .and_then(|seg| match &mut seg.kind {
                SegmentKind::Turn {
                    angle,
                    radius,
                    auto: false,
                } if radius.abs() < 1e-6 => Some(angle),
                _ => None,
            });
        match (heading, next_turn) {
            // Already flush: a turn this drag added has nothing left to do.
            (Some(h), Some(_))
                if inserted && crate::geom::vec::wrap_angle(h - here).abs() <= 1e-3 =>
            {
                path.segments.remove(i);
                inserted = false;
            }
            (Some(h), Some(angle)) => *angle = crate::geom::vec::wrap_angle(h - here),
            (Some(h), None) => {
                let turn = crate::geom::vec::wrap_angle(h - here);
                if turn.abs() > 1e-3 {
                    path.segments.insert(i, Segment::turn(turn, 0., false));
                    inserted = true;
                }
            }
            (None, Some(_)) if inserted => {
                path.segments.remove(i);
                inserted = false;
            }
            _ => {}
        }
        inserted
    }

    /// Overlay for the current tool and hover position.
    pub(super) fn preview(&self) -> Preview {
        if let Drag::Create { start, current } = self.drag {
            return self
                .created_shape(start, current)
                .map_or(Preview::None, |shape| Preview::Shape {
                    shape,
                    region: self.region_preview(),
                });
        }
        if let Some((from, to)) = self.measure {
            return Preview::Measure { from, to };
        }
        if !self.polygon.is_empty() {
            return Preview::Polygon {
                points: self.polygon.clone(),
                cursor: self.hover.map(|h| self.snap_point(h, &self.modifiers)),
                region: self.region_preview(),
            };
        }
        if self.pending == Some(Pending::DrawPath)
            && matches!(self.drag, Drag::None)
            && let (Some(hover), Some(path)) = (self.hover, self.active())
        {
            let mut ghost = path.clone();
            let from = ghost.segments.len();
            let (target, flush) = self.waypoint_target(hover, &self.modifiers);
            self.append(&mut ghost, target);
            Self::align(&mut ghost, flush);
            if ghost.segments.len() > from {
                return Preview::Ghost { path: ghost, from };
            }
        }
        Preview::None
    }

    fn region_preview(&self) -> Option<RegionColor> {
        (self.pending_layer() == Some(Layer::Region)).then(|| self.next_region_color())
    }
}
