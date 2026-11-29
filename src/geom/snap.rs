//! Snapping to regions.
//!
//! - [`snap_robot`]: puts the robot against a region. For a robot heading,
//!   the *contact outline* is where its rotation centre must be for the
//!   footprint to touch the region grown by a gap; a point near it snaps onto
//!   it, so whichever side faces the region touches it.
//! - [`snap`]: snaps a point to a region outline offset from the edges by a
//!   margin (its corners, edge midpoints and centre first).

use std::f64::consts::FRAC_PI_2;

use super::collision::segment_point_distance;
use super::shape::Shape;
use super::vec::{Vec2, wrap_angle};

/// A region's edges moved inwards by the snap margin.
#[derive(Clone, Debug, PartialEq)]
pub enum Outline {
    /// Convex polygon (also used for rectangles), counter-clockwise.
    Polygon(Vec<Vec2>),
    Circle {
        center: Vec2,
        radius: f64,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Snap {
    pub point: Vec2,
    /// Index of the region in the list passed to [`snap`].
    pub region: usize,
}

/// The outline `margin` inside `shape`, or `None` when the shape is too
/// small for it (it would vanish or turn inside out).
pub fn outline(shape: &Shape, margin: f64) -> Option<Outline> {
    match shape {
        Shape::Circle { center, radius } => {
            let r = radius - margin;
            (r > 1e-6).then_some(Outline::Circle {
                center: *center,
                radius: r,
            })
        }
        _ => {
            let mut pts = shape.vertices()?;
            if pts.len() < 3 {
                return None;
            }
            if signed_area(&pts) < 0. {
                pts.reverse();
            }
            if margin == 0. {
                return Some(Outline::Polygon(pts));
            }
            let inset = inset_convex(&pts, margin);
            // Collapsed or turned inside out: the margin is wider than the shape.
            (signed_area(&inset) > 1e-6 && edges_keep_direction(&pts, &inset))
                .then_some(Outline::Polygon(inset))
        }
    }
}

/// Snaps `p` to the nearest region outline within `capture` (mm): corners,
/// edge midpoints and centres first, then the outline itself.
pub fn snap(p: Vec2, regions: &[(usize, &Shape)], margin: f64, capture: f64) -> Option<Snap> {
    let mut best_point: Option<(f64, Snap)> = None;
    let mut best_edge: Option<(f64, Snap)> = None;
    let consider = |slot: &mut Option<(f64, Snap)>, d: f64, point: Vec2, region: usize| {
        if d <= capture && slot.is_none_or(|(bd, _)| d < bd) {
            *slot = Some((d, Snap { point, region }));
        }
    };

    for &(region, shape) in regions {
        let center = shape.center();
        consider(&mut best_point, p.distance(center), center, region);
        match outline(shape, margin) {
            Some(Outline::Polygon(pts)) => {
                let n = pts.len();
                for i in 0..n {
                    let (a, b) = (pts[i], pts[(i + 1) % n]);
                    consider(&mut best_point, p.distance(a), a, region);
                    let mid = a.lerp(b, 0.5);
                    consider(&mut best_point, p.distance(mid), mid, region);
                    let q = project(a, b, p);
                    consider(&mut best_edge, segment_point_distance(a, b, p), q, region);
                }
            }
            Some(Outline::Circle { center, radius }) => {
                let d = p - center;
                if d.length() > 1e-9 {
                    let q = center + d.normalized() * radius;
                    consider(&mut best_edge, p.distance(q), q, region);
                }
            }
            None => {}
        }
    }
    best_point.or(best_edge).map(|(_, s)| s)
}

/// Polygon for a region; circles become a 48-gon. Counter-clockwise.
fn region_polygon(shape: &Shape) -> Option<Vec<Vec2>> {
    let mut pts = match shape {
        Shape::Circle { center, radius } => (0..48)
            .map(|i| *center + Vec2::from_angle(std::f64::consts::TAU * i as f64 / 48.) * *radius)
            .collect(),
        _ => shape.vertices()?,
    };
    if pts.len() < 3 {
        return None;
    }
    if signed_area(&pts) < 0. {
        pts.reverse();
    }
    Some(pts)
}

/// Where the robot's rotation centre can be for its footprint (`body`:
/// corners relative to the centre, at the robot's heading) to touch `shape`
/// grown by `gap` (negative: overlap). A convex polygon, counter-clockwise.
pub fn contact_outline(shape: &Shape, gap: f64, body: &[Vec2]) -> Option<Vec<Vec2>> {
    let region = region_polygon(shape)?;
    let grown = if gap == 0. {
        region
    } else {
        inset_convex(&region, -gap)
    };
    if signed_area(&grown) <= 1e-6 {
        return None;
    }
    // Minkowski sum of the grown region and the footprint mirrored about the
    // centre: the centre is on its boundary exactly when the two touch.
    let sums: Vec<Vec2> = grown
        .iter()
        .flat_map(|&r| body.iter().map(move |&f| r - f))
        .collect();
    let hull = convex_hull(sums);
    (hull.len() >= 3).then_some(hull)
}

/// Snaps the robot's centre `p` onto the nearest contact outline within
/// `capture` (mm), approaching from outside or overlapping slightly.
pub fn snap_robot(
    p: Vec2,
    body: &[Vec2],
    regions: &[(usize, &Shape)],
    gap: f64,
    capture: f64,
) -> Option<Snap> {
    let mut best: Option<(f64, Snap)> = None;
    for &(region, shape) in regions {
        let Some(hull) = contact_outline(shape, gap, body) else {
            continue;
        };
        let n = hull.len();
        for i in 0..n {
            let (a, b) = (hull[i], hull[(i + 1) % n]);
            let d = segment_point_distance(a, b, p);
            if d <= capture && best.is_none_or(|(bd, _)| d < bd) {
                best = Some((
                    d,
                    Snap {
                        point: project(a, b, p),
                        region,
                    },
                ));
            }
        }
    }
    best.map(|(_, s)| s)
}

/// The edge of a polygonal region nearest to `p`, as its end points in
/// counter-clockwise order. `None` for circles, which have no edges.
pub fn nearest_edge(shape: &Shape, p: Vec2) -> Option<(Vec2, Vec2)> {
    if matches!(shape, Shape::Circle { .. }) {
        return None;
    }
    let pts = region_polygon(shape)?;
    let n = pts.len();
    (0..n)
        .map(|i| (pts[i], pts[(i + 1) % n]))
        .min_by(|(a, b), (c, d)| {
            segment_point_distance(*a, *b, p).total_cmp(&segment_point_distance(*c, *d, p))
        })
}

/// Outward normal of the region edge nearest to `p` (radial for circles).
pub fn nearest_edge_normal(shape: &Shape, p: Vec2) -> Option<Vec2> {
    if let Shape::Circle { center, .. } = shape {
        let d = p - *center;
        return (d.length() > 1e-9).then(|| d.normalized());
    }
    // Counter-clockwise polygon: the outside is to the right of each edge.
    nearest_edge(shape, p).map(|(a, b)| -(b - a).normalized().perp())
}

/// The heading closest to `heading` that lays one of the robot's four sides
/// flat against an edge with outward normal `normal`. Returned as `heading`
/// plus the smallest rotation, so it stays continuous with it.
pub fn flush_heading(normal: Vec2, heading: f64) -> f64 {
    // A side faces the edge when its outward normal (heading + k·90°) points
    // into the region, i.e. along -normal.
    let into = (-normal).angle();
    let turn = (0..4)
        .map(|k| wrap_angle(into - k as f64 * FRAC_PI_2 - heading))
        .min_by(|a, b| a.abs().total_cmp(&b.abs()))
        .unwrap_or(0.);
    heading + turn
}

/// Convex hull (Andrew's monotone chain), counter-clockwise, no collinear points.
fn convex_hull(mut pts: Vec<Vec2>) -> Vec<Vec2> {
    pts.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
    pts.dedup_by(|a, b| a.distance(*b) < 1e-9);
    if pts.len() < 3 {
        return pts;
    }
    let mut hull: Vec<Vec2> = Vec::with_capacity(pts.len() * 2);
    for pass in 0..2 {
        let start = hull.len();
        let iter: Box<dyn Iterator<Item = &Vec2>> = if pass == 0 {
            Box::new(pts.iter())
        } else {
            Box::new(pts.iter().rev())
        };
        for &p in iter {
            while hull.len() >= start + 2 {
                let (a, b) = (hull[hull.len() - 2], hull[hull.len() - 1]);
                if (b - a).cross(p - b) <= 1e-9 {
                    hull.pop();
                } else {
                    break;
                }
            }
            hull.push(p);
        }
        hull.pop();
    }
    hull
}

fn signed_area(pts: &[Vec2]) -> f64 {
    let n = pts.len();
    (0..n).map(|i| pts[i].cross(pts[(i + 1) % n])).sum::<f64>() / 2.
}

fn project(a: Vec2, b: Vec2, p: Vec2) -> Vec2 {
    let ab = b - a;
    let len2 = ab.dot(ab);
    let t = if len2 < 1e-12 {
        0.
    } else {
        ((p - a).dot(ab) / len2).clamp(0., 1.)
    };
    a + ab * t
}

/// Moves every edge of a counter-clockwise convex polygon inwards by `d` and
/// intersects neighbouring edges.
fn inset_convex(pts: &[Vec2], d: f64) -> Vec<Vec2> {
    let n = pts.len();
    // Each edge as (point on the shifted line, direction).
    let lines: Vec<(Vec2, Vec2)> = (0..n)
        .map(|i| {
            let (a, b) = (pts[i], pts[(i + 1) % n]);
            let dir = (b - a).normalized();
            (a + dir.perp() * d, dir)
        })
        .collect();
    (0..n)
        .map(|i| {
            let (p1, d1) = lines[(i + n - 1) % n];
            let (p2, d2) = lines[i];
            let denom = d1.cross(d2);
            if denom.abs() < 1e-9 {
                // Parallel neighbours (collinear vertex): keep the shifted vertex.
                return pts[i] + d2.perp() * d;
            }
            let t = (p2 - p1).cross(d2) / denom;
            p1 + d1 * t
        })
        .collect()
}

/// Every inset edge must still point the same way as the original edge;
/// otherwise the margin swallowed that edge and the outline is inside out.
fn edges_keep_direction(pts: &[Vec2], inset: &[Vec2]) -> bool {
    let n = pts.len();
    (0..n).all(|i| {
        let orig = pts[(i + 1) % n] - pts[i];
        let new = inset[(i + 1) % n] - inset[i];
        orig.dot(new) > 0.
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::collision::shape_clearance;
    use crate::geom::footprint::Robot;
    use crate::geom::vec::{Pose, vec2};

    fn robot() -> Robot {
        Robot {
            length: 300.,
            width: 200.,
            offset: Vec2::ZERO,
            margin: 0.,
        }
    }

    /// Body corners relative to the centre at `theta`.
    fn body(theta: f64) -> Vec<Vec2> {
        robot()
            .corners(Pose {
                x: 0.,
                y: 0.,
                theta,
            })
            .to_vec()
    }

    #[test]
    fn robot_front_snaps_against_an_edge() {
        // Region spanning x 1000..1400; the robot drives along +x towards it.
        let r = Shape::Rect {
            center: vec2(1200., 500.),
            size: vec2(400., 400.),
            rotation: 0.,
        };
        let s = snap_robot(vec2(840., 480.), &body(0.), &[(0, &r)], 0., 20.).unwrap();
        // Centre half a length (150) before the edge: the front face touches.
        assert!(
            (s.point.x - 850.).abs() < 1e-9 && (s.point.y - 480.).abs() < 1e-9,
            "{:?}",
            s.point
        );
        let corners = robot().corners(Pose {
            x: s.point.x,
            y: s.point.y,
            theta: 0.,
        });
        assert!(shape_clearance(&corners, &r) < 1e-6);

        // With a 30 mm gap the robot stops 30 mm short; slightly overlapping also snaps out.
        let s = snap_robot(vec2(835., 480.), &body(0.), &[(0, &r)], 30., 20.).unwrap();
        assert!((s.point.x - 820.).abs() < 1e-9, "{:?}", s.point);
        let corners = robot().corners(Pose {
            x: s.point.x,
            y: s.point.y,
            theta: 0.,
        });
        assert!((shape_clearance(&corners, &r) - 30.).abs() < 1e-6);

        // Far away: no snap.
        assert_eq!(
            snap_robot(vec2(500., 480.), &body(0.), &[(0, &r)], 0., 20.),
            None
        );
    }

    #[test]
    fn robot_side_snaps_when_driving_past() {
        // Robot heading +x passes below the region: its left side touches the bottom edge.
        let r = Shape::Rect {
            center: vec2(1200., 500.),
            size: vec2(400., 400.),
            rotation: 0.,
        };
        let s = snap_robot(vec2(1200., 210.), &body(0.), &[(0, &r)], 0., 20.).unwrap();
        // Half the width (100) below the bottom edge at y = 300.
        assert!(
            (s.point.y - 200.).abs() < 1e-9 && (s.point.x - 1200.).abs() < 1e-9,
            "{:?}",
            s.point
        );
    }

    #[test]
    fn robot_touches_a_circle_region() {
        let r = Shape::Circle {
            center: vec2(0., 0.),
            radius: 100.,
        };
        // Heading +x, the side (100 mm from the centre) faces the circle: centre near y = -200.
        let s = snap_robot(vec2(0., -210.), &body(0.), &[(4, &r)], 0., 20.).unwrap();
        assert_eq!(s.region, 4);
        let corners = robot().corners(Pose {
            x: s.point.x,
            y: s.point.y,
            theta: 0.,
        });
        // Touching within the 48-gon's approximation of the circle.
        assert!(
            shape_clearance(&corners, &r) < 2.,
            "{}",
            shape_clearance(&corners, &r)
        );
    }

    #[test]
    fn nearest_edge_normals_point_outwards() {
        let r = Shape::Rect {
            center: vec2(1200., 500.),
            size: vec2(400., 400.),
            rotation: 0.,
        };
        assert!(
            nearest_edge_normal(&r, vec2(850., 480.))
                .unwrap()
                .distance(vec2(-1., 0.))
                < 1e-9
        );
        assert!(
            nearest_edge_normal(&r, vec2(1200., 150.))
                .unwrap()
                .distance(vec2(0., -1.))
                < 1e-9
        );
        let c = Shape::Circle {
            center: vec2(0., 0.),
            radius: 50.,
        };
        assert!(
            nearest_edge_normal(&c, vec2(0., 200.))
                .unwrap()
                .distance(vec2(0., 1.))
                < 1e-9
        );
    }

    #[test]
    fn flush_heading_takes_the_smallest_rotation() {
        let deg = f64::to_radians;
        // Edge facing -x (the region is to the right of the robot).
        let n = vec2(-1., 0.);
        // Arriving at 28°: turning to 0° puts the front flat against it.
        assert!((flush_heading(n, deg(28.)) - 0.).abs() < 1e-9);
        // Arriving at 68°: 90° is closer; the right side (heading - 90°) faces the edge.
        assert!((flush_heading(n, deg(68.)) - deg(90.)).abs() < 1e-9);
        // Already flush: no turn. Continuous with the input, no ±2π jumps.
        assert!((flush_heading(n, deg(180.)) - deg(180.)).abs() < 1e-9);
        assert!((flush_heading(n, deg(355.)) - deg(360.)).abs() < 1e-9);
    }

    #[test]
    fn hull_of_a_square_cloud() {
        let pts = vec![
            vec2(0., 0.),
            vec2(2., 0.),
            vec2(1., 1.),
            vec2(2., 2.),
            vec2(0., 2.),
            vec2(1., 0.),
        ];
        let hull = convex_hull(pts);
        assert_eq!(hull.len(), 4);
        assert!(signed_area(&hull) > 0.);
    }

    fn square() -> Shape {
        // 400 × 200 rectangle from (0, 0) to (400, 200).
        Shape::Rect {
            center: vec2(200., 100.),
            size: vec2(400., 200.),
            rotation: 0.,
        }
    }

    #[test]
    fn rect_outline_is_inset_by_the_margin() {
        let Some(Outline::Polygon(pts)) = outline(&square(), 50.) else {
            panic!()
        };
        let xs = pts
            .iter()
            .map(|p| p.x)
            .fold((f64::MAX, f64::MIN), |(lo, hi), x| (lo.min(x), hi.max(x)));
        let ys = pts
            .iter()
            .map(|p| p.y)
            .fold((f64::MAX, f64::MIN), |(lo, hi), y| (lo.min(y), hi.max(y)));
        assert!(
            (xs.0 - 50.).abs() < 1e-9 && (xs.1 - 350.).abs() < 1e-9,
            "{xs:?}"
        );
        assert!(
            (ys.0 - 50.).abs() < 1e-9 && (ys.1 - 150.).abs() < 1e-9,
            "{ys:?}"
        );

        // Negative margins grow the outline; a margin wider than the shape removes it.
        let Some(Outline::Polygon(out)) = outline(&square(), -20.) else {
            panic!()
        };
        assert!(out.iter().any(|p| (p.x + 20.).abs() < 1e-9));
        assert_eq!(outline(&square(), 120.), None);
    }

    #[test]
    fn rotated_and_clockwise_polygons_inset_inwards() {
        let rotated = Shape::Rect {
            center: vec2(0., 0.),
            size: vec2(200., 200.),
            rotation: 0.7,
        };
        let Some(Outline::Polygon(pts)) = outline(&rotated, 50.) else {
            panic!()
        };
        for p in &pts {
            // Half-diagonal of the inset 100 × 100 square.
            assert!((p.length() - 50f64.hypot(50.)).abs() < 1e-6, "{p:?}");
        }
        let cw = Shape::Polygon {
            points: vec![
                vec2(0., 0.),
                vec2(0., 100.),
                vec2(100., 100.),
                vec2(100., 0.),
            ],
        };
        let Some(Outline::Polygon(pts)) = outline(&cw, 10.) else {
            panic!()
        };
        assert!(
            pts.iter()
                .all(|p| p.x > 9. && p.x < 91. && p.y > 9. && p.y < 91.),
            "{pts:?}"
        );
    }

    #[test]
    fn circle_outline() {
        let c = Shape::Circle {
            center: vec2(10., 10.),
            radius: 100.,
        };
        assert_eq!(
            outline(&c, 30.),
            Some(Outline::Circle {
                center: vec2(10., 10.),
                radius: 70.
            })
        );
        assert_eq!(outline(&c, 100.), None);
    }

    #[test]
    fn snaps_to_points_before_edges() {
        let r = square();
        let regions = [(0, &r)];
        // Near the inset corner (50, 50): the corner wins.
        let s = snap(vec2(56., 47.), &regions, 50., 10.).unwrap();
        assert_eq!(s.point, vec2(50., 50.));
        // Near the inset bottom edge, away from corners and midpoints: projected onto it.
        let s = snap(vec2(120., 54.), &regions, 50., 10.).unwrap();
        assert_eq!(s.point, vec2(120., 50.));
        // Near the centre.
        assert_eq!(
            snap(vec2(203., 98.), &regions, 50., 10.).unwrap().point,
            vec2(200., 100.)
        );
        // Too far from everything.
        assert_eq!(snap(vec2(120., 80.), &regions, 50., 10.), None);
    }

    #[test]
    fn snaps_onto_a_circle_outline() {
        let c = Shape::Circle {
            center: vec2(0., 0.),
            radius: 100.,
        };
        let s = snap(vec2(0., 64.), &[(3, &c)], 40., 10.).unwrap();
        assert_eq!((s.point, s.region), (vec2(0., 60.), 3));
    }
}
