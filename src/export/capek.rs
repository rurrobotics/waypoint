use std::fmt::Write;

use anyhow::{Result, bail};

use super::Exporter;
use crate::geom::vec::wrap_angle;
use crate::geom::{Path, SegmentKind, Vec2};
use crate::model::Doc;

/// Writes each path as Rust statements for a capek drivetrain: `set_pose` at
/// the start, `turn` for turns in place, `backward` for reverse straights and
/// `follow` with a route of waypoints for everything driven forwards.
///
/// Capek routes join waypoints with quintic Hermite curves whose tangents are
/// as long as the chord, so arcs and Hermite segments come out close to, not
/// exactly, as edited. Routes only drive forwards, so reverse curves fail.
pub struct CapekExporter;

/// Capek's `route::MAX_WAYPOINTS`.
const MAX_WAYPOINTS: usize = 16;
/// Headings closer than this are aligned (capek uses 1e-4 rad).
const ALIGNED: f64 = 1e-4;

impl Exporter for CapekExporter {
    fn name(&self) -> &'static str {
        "Capek"
    }

    fn extension(&self) -> &'static str {
        "rs"
    }

    fn description(&self) -> &'static str {
        "Rust code for a capek drivetrain: turns, reverse straights and waypoint routes."
    }

    fn shows_code(&self) -> bool {
        true
    }

    fn export(&self, doc: &Doc) -> Result<String> {
        let mut out = String::new();
        for (i, path) in doc.paths.iter().enumerate() {
            if i > 0 {
                out.push('\n');
            }
            write_path(&mut out, path)?;
        }
        Ok(out)
    }
}

/// A waypoint waiting in the current route.
struct Point {
    at: Vec2,
    slope: Option<f64>,
}

fn write_path(out: &mut String, path: &Path) -> Result<()> {
    let s = path.start;
    writeln!(out, "// {}", path.name.replace(['\n', '\r'], " "))?;
    writeln!(
        out,
        "r.drive.set_pose(Pose {{ x: {}.mm(), y: {}.mm(), heading: {}.deg() }});",
        num(s.x),
        num(s.y),
        deg(s.theta)
    )?;
    let mut route: Vec<Point> = Vec::new();
    let mut pose = s;
    for (i, seg) in path.segments.iter().enumerate() {
        let end = seg.end_pose(pose);
        match seg.kind {
            _ if seg.is_in_place() => {
                flush(out, &mut route)?;
                let SegmentKind::Turn { angle, .. } = seg.kind else {
                    unreachable!()
                };
                if angle.abs() > ALIGNED {
                    writeln!(
                        out,
                        "r.drive.turn({}.deg()).await;",
                        num(angle.to_degrees())
                    )?;
                }
            }
            SegmentKind::Straight { to } if seg.reverse => {
                flush(out, &mut route)?;
                let d = to.distance(pose.pos());
                writeln!(out, "r.drive.backward({}.mm()).await;", num(d))?;
            }
            SegmentKind::Straight { to } => route.push(Point {
                at: to,
                slope: None,
            }),
            _ if seg.reverse => bail!(
                "\"{}\" segment {} is a reverse curve, but capek routes only drive forwards",
                path.name,
                i + 1
            ),
            _ => {
                // A curve leaves the previous waypoint along its slope; a
                // straight's slope is its own direction. A route that starts
                // with a curve leaves along the chord (capek has no start slope).
                if let Some(p) = route.last_mut() {
                    p.slope.get_or_insert(pose.theta);
                }
                route.push(Point {
                    at: end.pos(),
                    slope: Some(end.theta),
                });
            }
        }
        if route.len() == MAX_WAYPOINTS {
            flush(out, &mut route)?;
        }
        pose = end;
    }
    flush(out, &mut route)
}

fn flush(out: &mut String, route: &mut Vec<Point>) -> Result<()> {
    if route.is_empty() {
        return Ok(());
    }
    writeln!(out, "r.drive.follow(&Route::from_slice(&[")?;
    for p in route.drain(..) {
        let (x, y) = (num(p.at.x), num(p.at.y));
        match p.slope {
            Some(a) => writeln!(
                out,
                "    Waypoint::with_slope({x}.mm(), {y}.mm(), {}.deg()),",
                deg(a)
            )?,
            None => writeln!(out, "    Waypoint::at({x}.mm(), {y}.mm()),")?,
        }
    }
    writeln!(out, "]).unwrap()).await;")?;
    Ok(())
}

/// A float literal capek's `UnitExt` resolves to `f32`: always has a dot,
/// micrometre precision, negatives in parentheses for the method call.
fn num(v: f64) -> String {
    let v = if v.abs() < 5e-4 { 0. } else { v };
    let mut s = format!("{v:.3}");
    while s.ends_with('0') && !s.ends_with(".0") {
        s.pop();
    }
    if v < 0. { format!("({s})") } else { s }
}

fn deg(rad: f64) -> String {
    num(wrap_angle(rad).to_degrees())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::{Pose, Segment, vec2};

    fn export(path: Path) -> Result<String> {
        let mut doc = Doc::default();
        doc.paths.push(path);
        CapekExporter.export(&doc)
    }

    #[test]
    fn numbers_are_f32_literals() {
        assert_eq!(num(250.), "250.0");
        assert_eq!(num(12.3456), "12.346");
        assert_eq!(num(-90.), "(-90.0)");
        assert_eq!(num(-1e-6), "0.0");
    }

    #[test]
    fn turns_reverse_straights_and_routes() {
        let mut path = Path::new(
            "Match A",
            Pose {
                x: 250.,
                y: 250.,
                theta: 0.,
            },
        );
        path.push_straight(vec2(250., 1000.), false, true);
        path.push_arc_through(vec2(800., 1300.), false);
        path.push_straight(vec2(500., 1300.), true, true);
        let text = export(path).unwrap();
        let body: Vec<&str> = text
            .lines()
            .skip_while(|l| !l.contains("Match A"))
            .collect();
        assert_eq!(
            body[1],
            "r.drive.set_pose(Pose { x: 250.0.mm(), y: 250.0.mm(), heading: 0.0.deg() });"
        );
        assert_eq!(body[2], "r.drive.turn(90.0.deg()).await;");
        assert_eq!(body[3], "r.drive.follow(&Route::from_slice(&[");
        // The straight takes its heading as slope because a curve follows.
        assert_eq!(
            body[4],
            "    Waypoint::with_slope(250.0.mm(), 1000.0.mm(), 90.0.deg()),"
        );
        assert!(
            body[5].starts_with("    Waypoint::with_slope(800.0.mm(), 1300.0.mm(), "),
            "{text}"
        );
        assert_eq!(body[6], "]).unwrap()).await;");
        assert_eq!(
            body[body.len() - 1],
            "r.drive.backward(300.0.mm()).await;",
            "{text}"
        );
        assert_eq!(
            text.lines()
                .filter(|l| l.starts_with("//"))
                .collect::<Vec<_>>(),
            ["// Match A"]
        );
    }

    #[test]
    fn path_names_stay_one_comment_line() {
        let text = export(Path::new("A\nr.drive.forward()", Pose::default())).unwrap();
        assert!(text.starts_with("// A r.drive.forward()\n"), "{text}");
    }

    #[test]
    fn reverse_curves_fail() {
        let mut path = Path::new("Back", Pose::default());
        path.segments.push(Segment::turn(1., 300., true));
        let err = export(path).unwrap_err().to_string();
        assert!(err.contains("reverse curve"), "{err}");
    }

    #[test]
    fn long_routes_are_split() {
        let mut path = Path::new("Long", Pose::default());
        for i in 1..=20 {
            path.segments
                .push(Segment::straight(vec2(i as f64 * 10., 0.), false));
        }
        assert_eq!(export(path).unwrap().matches("r.drive.follow").count(), 2);
    }
}
