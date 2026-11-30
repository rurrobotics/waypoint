//! Drives the real workspace through gpui's headless test platform.

use gpui::{Entity, Modifiers, MouseButton, Point, TestAppContext, VisualTestContext, point, px};

use super::{Pending, REGION_GAPS, SegTool, Workspace};
use crate::geom::{SegmentKind, Shape, vec2};
use crate::theme::Theme;
use crate::ui::canvas::Selection;
use crate::ui::dock::{PanelId, Side};
use crate::ui::fields::Field;

fn setup(cx: &mut TestAppContext) -> (Entity<Workspace>, &mut VisualTestContext) {
    let (ws, cx) = cx.add_window_view(|window, cx| {
        Theme::sync(window, cx);
        super::bind_keys(cx);
        let mut w = Workspace::new(window, cx);
        // Independent of what the shipped default template contains.
        w.doc = crate::model::Doc::default();
        w
    });
    // The first frame records the canvas bounds, the next one fits the table.
    for _ in 0..2 {
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
    }
    (ws, cx)
}

/// Screen position of a table point (mm).
fn at(ws: &Entity<Workspace>, cx: &mut VisualTestContext, x: f64, y: f64) -> Point<gpui::Pixels> {
    ws.read_with(cx, |w, _| {
        let s = w.xform().expect("view is fitted").to_screen(vec2(x, y));
        point(px(s.x as f32), px(s.y as f32))
    })
}

fn click(ws: &Entity<Workspace>, cx: &mut VisualTestContext, x: f64, y: f64) {
    let p = at(ws, cx, x, y);
    cx.simulate_mouse_move(p, None, Modifiers::none());
    cx.simulate_click(p, Modifiers::none());
    cx.run_until_parked();
}

fn drag(ws: &Entity<Workspace>, cx: &mut VisualTestContext, from: (f64, f64), to: (f64, f64)) {
    drag_with(ws, cx, from, to, Modifiers::none());
}

fn drag_with(
    ws: &Entity<Workspace>,
    cx: &mut VisualTestContext,
    from: (f64, f64),
    to: (f64, f64),
    m: Modifiers,
) {
    let a = at(ws, cx, from.0, from.1);
    let b = at(ws, cx, to.0, to.1);
    cx.simulate_mouse_move(a, None, m);
    cx.simulate_mouse_down(a, MouseButton::Left, m);
    for i in 1..=8 {
        let t = i as f32 / 8.;
        let p = point(a.x + (b.x - a.x) * t, a.y + (b.y - a.y) * t);
        cx.simulate_mouse_move(p, MouseButton::Left, m);
    }
    cx.simulate_mouse_up(b, MouseButton::Left, m);
    cx.run_until_parked();
}

fn set_seg_tool(ws: &Entity<Workspace>, cx: &mut VisualTestContext, tool: SegTool) {
    ws.update(cx, |w, cx| {
        w.seg_tool = tool;
        cx.notify();
    });
}

#[gpui::test]
fn draws_path_with_every_segment_kind(cx: &mut TestAppContext) {
    let (ws, cx) = setup(cx);

    cx.simulate_keystrokes("p");
    assert_eq!(ws.read_with(cx, |w, _| w.pending), Some(Pending::DrawPath));
    click(&ws, cx, 300., 300.); // start
    click(&ws, cx, 1200., 300.); // straight ahead
    click(&ws, cx, 1200., 1000.); // straight to the left: auto turn first
    set_seg_tool(&ws, cx, SegTool::TurnArc);
    click(&ws, cx, 1700., 1400.);
    set_seg_tool(&ws, cx, SegTool::Hermite);
    click(&ws, cx, 2500., 1000.);
    set_seg_tool(&ws, cx, SegTool::TurnInPlace);
    click(&ws, cx, 2500., 300.);

    ws.read_with(cx, |w, _| {
        let path = &w.doc.paths[0];
        let kinds: Vec<&str> = path
            .segments
            .iter()
            .map(|s| match s.kind {
                SegmentKind::Straight { .. } => "straight",
                SegmentKind::Turn { .. } if s.is_in_place() => "spin",
                SegmentKind::Turn { .. } => "arc",
                SegmentKind::Hermite { .. } => "hermite",
            })
            .collect();
        assert_eq!(
            kinds,
            ["straight", "spin", "straight", "arc", "hermite", "spin"]
        );
        assert!(path.discontinuities().is_empty());
        let end = path.end_pose();
        assert!((end.x - 2500.).abs() < 1e-6 && (end.y - 1000.).abs() < 1e-6);
        assert!(
            (end.theta.to_degrees() + 90.).abs() < 1e-6,
            "faces down towards the last click"
        );
        assert_eq!(w.selection, Selection::Waypoint { path: 0, index: 6 });
    });

    // Enter ends the session; further clicks select instead of adding.
    cx.simulate_keystrokes("enter");
    click(&ws, cx, 2000., 1800.);
    ws.read_with(cx, |w, _| {
        assert_eq!(w.pending, None);
        assert_eq!(w.doc.paths[0].segments.len(), 6);
    });
}

#[gpui::test]
fn dragging_a_waypoint_is_one_undo_step(cx: &mut TestAppContext) {
    let (ws, cx) = setup(cx);
    cx.simulate_keystrokes("p");
    click(&ws, cx, 300., 300.);
    click(&ws, cx, 1200., 300.);
    click(&ws, cx, 1200., 1000.);
    cx.simulate_keystrokes("enter");

    drag(&ws, cx, (1200., 1000.), (1500., 1200.));
    ws.read_with(cx, |w, _| {
        let SegmentKind::Straight { to } = w.doc.paths[0].segments[2].kind else {
            panic!()
        };
        assert!(to.distance(vec2(1500., 1200.)) < 10., "{to:?}");
        // The auto turn followed so the straight stays aligned.
        assert!(w.doc.paths[0].discontinuities().is_empty());
    });

    cx.simulate_keystrokes("secondary-z");
    cx.run_until_parked();
    ws.read_with(cx, |w, _| {
        let SegmentKind::Straight { to } = w.doc.paths[0].segments[2].kind else {
            panic!()
        };
        assert_eq!(to, vec2(1200., 1000.));
    });

    cx.simulate_keystrokes("secondary-shift-z");
    cx.run_until_parked();
    ws.read_with(cx, |w, _| {
        let SegmentKind::Straight { to } = w.doc.paths[0].segments[2].kind else {
            panic!()
        };
        assert!(to.distance(vec2(1500., 1200.)) < 10.);
    });
}

#[gpui::test]
fn obstacle_on_the_path_is_reported(cx: &mut TestAppContext) {
    let (ws, cx) = setup(cx);
    cx.simulate_keystrokes("p");
    click(&ws, cx, 300., 1000.);
    click(&ws, cx, 2700., 1000.);
    cx.simulate_keystrokes("enter");

    // New obstacle is a one-shot: one drag draws it, then back to selecting.
    cx.simulate_keystrokes("o");
    drag(&ws, cx, (1400., 900.), (1600., 1100.));

    ws.update(cx, |w, _| {
        assert_eq!(w.pending, None);
        assert_eq!(w.doc.map.obstacles.len(), 1);
        let report = w
            .ensure_analysis()
            .report
            .clone()
            .expect("active path is analysed");
        assert_eq!(report.events, 1);
        assert_eq!(report.min_clearance.unwrap().0, 0.);
    });

    // The new obstacle is selected; deleting it clears the path again.
    assert_eq!(ws.read_with(cx, |w, _| w.selection), Selection::Obstacle(0));
    cx.simulate_keystrokes("delete");
    cx.run_until_parked();
    ws.update(cx, |w, _| {
        assert!(w.doc.map.obstacles.is_empty());
        assert_eq!(w.ensure_analysis().report.as_ref().unwrap().events, 0);
    });
}

#[gpui::test]
fn editing_a_field_by_typing(cx: &mut TestAppContext) {
    let (ws, cx) = setup(cx);
    ws.update_in(cx, |w, window, cx| {
        w.start_edit(Field::RobotLength, window, cx)
    });
    cx.run_until_parked();
    cx.simulate_keystrokes("4 2 0 enter");
    cx.run_until_parked();
    ws.read_with(cx, |w, _| {
        assert_eq!(w.doc.robot.length, 420.);
        assert!(w.edit.is_none());
    });
    cx.simulate_keystrokes("secondary-z");
    cx.run_until_parked();
    ws.read_with(cx, |w, _| assert_eq!(w.doc.robot.length, 300.));
}

#[gpui::test]
fn shift_drag_draws_a_square_region(cx: &mut TestAppContext) {
    let (ws, cx) = setup(cx);
    cx.simulate_keystrokes("r");
    drag_with(&ws, cx, (500., 500.), (900., 700.), Modifiers::shift());
    cx.simulate_keystrokes("r");
    drag(&ws, cx, (1500., 500.), (1900., 700.));

    ws.read_with(cx, |w, _| {
        let sizes: Vec<_> = w
            .doc
            .map
            .regions
            .iter()
            .map(|r| match r.shape {
                Shape::Rect { size, .. } => size,
                _ => panic!("expected rectangles"),
            })
            .collect();
        assert_eq!(sizes, [vec2(400., 400.), vec2(400., 200.)]);
        assert_eq!(w.pending, None);
    });
}

#[gpui::test]
fn docks_resize_and_panels_move(cx: &mut TestAppContext) {
    let (ws, cx) = setup(cx);
    let width = ws.read_with(cx, |w, _| w.layout.left.width);

    // The handle sits just right of the left dock.
    let y = px(400.);
    let x = px(width + 2.);
    cx.simulate_mouse_move(point(x, y), None, Modifiers::none());
    cx.simulate_mouse_down(point(x, y), MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(point(x + px(100.), y), MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(point(x + px(100.), y), MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    ws.read_with(cx, |w, _| {
        assert!(
            (w.layout.left.width - (width + 100.)).abs() < 0.5,
            "{}",
            w.layout.left.width
        )
    });

    // Move every panel to the right: the left dock disappears and the canvas grows.
    let canvas_before = ws.read_with(cx, |w, _| w.canvas_bounds.get().unwrap().size.width);
    ws.update(cx, |w, cx| {
        w.move_panel(PanelId::Selected, Side::Right, None, cx);
        w.move_panel(
            PanelId::Outline,
            Side::Right,
            Some(PanelId::Environment),
            cx,
        );
    });
    for _ in 0..2 {
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
    }
    ws.read_with(cx, |w, _| {
        assert!(w.layout.left.panels.is_empty());
        assert_eq!(
            w.layout.right.panels,
            [
                PanelId::Robot,
                PanelId::Outline,
                PanelId::Environment,
                PanelId::Project,
                PanelId::Selected
            ]
        );
        assert!(w.canvas_bounds.get().unwrap().size.width > canvas_before);
    });
}

#[gpui::test]
fn project_saves_and_loads_as_plain_json(cx: &mut TestAppContext) {
    let (ws, cx) = setup(cx);
    cx.simulate_keystrokes("p");
    click(&ws, cx, 300., 300.);
    click(&ws, cx, 1500., 300.);
    cx.simulate_keystrokes("enter");

    let file = std::env::temp_dir().join(format!("waypoint-ui-{}.json", std::process::id()));
    let saved = ws.update(cx, |w, cx| {
        w.write_project(file.clone(), cx);
        assert!(!w.dirty);
        w.doc.clone()
    });
    let json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!(json["paths"][0]["segments"][0]["type"], "straight");

    ws.update(cx, |w, cx| {
        w.doc.paths.clear();
        w.load_project(file.clone(), cx);
        assert_eq!(w.doc, saved);
        assert_eq!(w.active_path, Some(0));
    });
    std::fs::remove_file(file).ok();
}

#[gpui::test]
fn new_project_from_a_saved_template(cx: &mut TestAppContext) {
    let (ws, cx) = setup(cx);
    let dir = std::env::temp_dir().join(format!("waypoint-ui-templates-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();

    // A table with one obstacle and a path, saved as a template.
    cx.simulate_keystrokes("o");
    drag(&ws, cx, (1400., 900.), (1600., 1100.));
    cx.simulate_keystrokes("p");
    click(&ws, cx, 300., 300.);
    click(&ws, cx, 900., 300.);
    cx.simulate_keystrokes("enter");
    ws.update(cx, |w, cx| {
        w.templates_dir = Some(dir.clone());
        w.save_template(cx);
        w.dirty = false; // skip the discard prompt
    });

    cx.simulate_keystrokes("secondary-n");
    let template = ws.read_with(cx, |w, _| {
        assert!(w.new_menu);
        let all = crate::model::template::list(w.templates_dir.as_deref());
        assert_eq!(all.len(), crate::model::template::shipped().len() + 1);
        all.last().unwrap().clone()
    });
    ws.update_in(cx, |w, window, cx| {
        w.new_from_template(template, window, cx)
    });
    cx.run_until_parked();

    ws.read_with(cx, |w, _| {
        assert!(!w.new_menu);
        assert_eq!(w.doc.map.obstacles.len(), 1);
        assert!(w.doc.paths.is_empty(), "templates carry no paths");
        assert!(w.project_path.is_none());
    });
    std::fs::remove_dir_all(&dir).ok();
}

#[gpui::test]
fn starts_from_the_shipped_default_template(cx: &mut TestAppContext) {
    let (ws, _cx) = cx.add_window_view(|window, cx| {
        Theme::sync(window, cx);
        Workspace::new(window, cx)
    });
    let expected = crate::model::template::default().doc;
    ws.read_with(_cx, |w, _| assert_eq!(w.doc, expected));
}

#[gpui::test]
fn measure_drag_shows_distance(cx: &mut TestAppContext) {
    let (ws, cx) = setup(cx);
    cx.simulate_keystrokes("m");
    assert_eq!(ws.read_with(cx, |w, _| w.pending), Some(Pending::Measure));
    drag(&ws, cx, (500., 500.), (1500., 500.));
    ws.read_with(cx, |w, _| {
        let (a, b) = w.measure.expect("measurement kept after release");
        assert_eq!(a.distance(b), 1000.);
        assert!(matches!(
            w.preview(),
            crate::ui::canvas::Preview::Measure { .. }
        ));
        assert_eq!(w.pending, None);
    });
}

#[gpui::test]
fn shift_measure_snaps_to_orthogonal_and_diagonal(cx: &mut TestAppContext) {
    let (ws, cx) = setup(cx);
    let measured = |ws: &Entity<Workspace>, cx: &mut VisualTestContext| {
        ws.read_with(cx, |w, _| w.measure.expect("measurement kept"))
    };

    // Nearly horizontal → horizontal.
    cx.simulate_keystrokes("m");
    drag_with(&ws, cx, (500., 500.), (1500., 560.), Modifiers::shift());
    let (a, b) = measured(&ws, cx);
    assert!(
        (b.y - a.y).abs() < 1e-6 && (b.x - 1500.).abs() < 1.,
        "{a:?} {b:?}"
    );

    // Near 45° → exactly diagonal.
    cx.simulate_keystrokes("m");
    drag_with(&ws, cx, (500., 500.), (1000., 1060.), Modifiers::shift());
    let (a, b) = measured(&ws, cx);
    let d = b - a;
    assert!((d.x - d.y).abs() < 1e-6 && d.x > 0., "{d:?}");

    // Nearly vertical, downwards → vertical.
    cx.simulate_keystrokes("m");
    drag_with(&ws, cx, (1500., 1500.), (1530., 600.), Modifiers::shift());
    let (a, b) = measured(&ws, cx);
    assert!((b.x - a.x).abs() < 1e-6 && b.y < a.y, "{a:?} {b:?}");
}

/// Table position of a handle of the selected shape.
fn shape_handle_at(
    ws: &Entity<Workspace>,
    cx: &mut VisualTestContext,
    h: crate::ui::canvas::ShapeHandle,
) -> (f64, f64) {
    ws.read_with(cx, |w, _| {
        let x = w.xform().unwrap();
        let (_, at, _) = crate::ui::canvas::shape_handles(w.selected_shape().unwrap(), &x)
            .into_iter()
            .find(|(k, _, _)| *k == h)
            .expect("handle exists");
        let p = x.to_world(at);
        (p.x, p.y)
    })
}

fn set_obstacle(ws: &Entity<Workspace>, cx: &mut VisualTestContext, shape: Shape) {
    ws.update(cx, |w, cx| {
        w.doc.map.obstacles = vec![crate::model::Obstacle {
            name: "Box".into(),
            shape,
            hidden: false,
            snap: true,
        }];
        w.selection = Selection::Obstacle(0);
        w.refresh(cx);
    });
    cx.run_until_parked();
}

fn obstacle(ws: &Entity<Workspace>, cx: &mut VisualTestContext) -> Shape {
    ws.read_with(cx, |w, _| w.doc.map.obstacles[0].shape.clone())
}

#[gpui::test]
fn rect_handles_resize_and_rotate(cx: &mut TestAppContext) {
    use crate::ui::canvas::ShapeHandle;
    let (ws, cx) = setup(cx);
    set_obstacle(
        &ws,
        cx,
        Shape::Rect {
            center: vec2(1500., 1000.),
            size: vec2(200., 200.),
            rotation: 0.,
        },
    );

    // Corner 2 is (+x, +y); the opposite corner (1400, 900) stays put.
    let corner = shape_handle_at(&ws, cx, ShapeHandle::Corner(2));
    assert!(
        (corner.0 - 1600.).abs() < 1. && (corner.1 - 1100.).abs() < 1.,
        "{corner:?}"
    );
    drag(&ws, cx, corner, (1800., 1300.));
    let Shape::Rect {
        center,
        size,
        rotation,
    } = obstacle(&ws, cx)
    else {
        panic!()
    };
    assert_eq!(
        (center, size, rotation),
        (vec2(1600., 1100.), vec2(400., 400.), 0.)
    );

    // The knob sits above the top edge; dragging it to the right turns -90°.
    let knob = shape_handle_at(&ws, cx, ShapeHandle::Rotate);
    assert!(knob.1 > 1300. && (knob.0 - 1600.).abs() < 1., "{knob:?}");
    drag(&ws, cx, knob, (2200., 1100.));
    let Shape::Rect {
        center: c2,
        size: s2,
        rotation,
    } = obstacle(&ws, cx)
    else {
        panic!()
    };
    assert_eq!((c2, s2), (center, size), "rotation keeps centre and size");
    assert!(
        (rotation.to_degrees() + 90.).abs() < 0.5,
        "{}",
        rotation.to_degrees()
    );

    // Each drag is one undo step.
    cx.simulate_keystrokes("secondary-z");
    cx.run_until_parked();
    assert!(matches!(obstacle(&ws, cx), Shape::Rect { rotation, .. } if rotation == 0.));
}

#[gpui::test]
fn circle_radius_and_polygon_vertex_handles(cx: &mut TestAppContext) {
    use crate::ui::canvas::ShapeHandle;
    let (ws, cx) = setup(cx);
    set_obstacle(
        &ws,
        cx,
        Shape::Circle {
            center: vec2(1500., 1000.),
            radius: 100.,
        },
    );
    let h = shape_handle_at(&ws, cx, ShapeHandle::Radius);
    drag(&ws, cx, h, (1800., 1000.));
    assert_eq!(
        obstacle(&ws, cx),
        Shape::Circle {
            center: vec2(1500., 1000.),
            radius: 300.
        }
    );

    let square = vec![
        vec2(1000., 1000.),
        vec2(1400., 1000.),
        vec2(1400., 1400.),
        vec2(1000., 1400.),
    ];
    set_obstacle(
        &ws,
        cx,
        Shape::Polygon {
            points: square.clone(),
        },
    );
    // Pulling a corner inwards past the diagonal would make it concave: the
    // vertex stops at the last convex position on the way.
    let v = shape_handle_at(&ws, cx, ShapeHandle::Vertex(2));
    drag(&ws, cx, v, (1100., 1100.));
    let Shape::Polygon { points } = obstacle(&ws, cx) else {
        panic!()
    };
    assert!(crate::geom::shape::is_convex(&points));
    assert!(
        points[2].x + points[2].y >= 2400. && points[2] != square[2],
        "{:?}",
        points[2]
    );
    // Pulling it outwards is fine.
    let v = shape_handle_at(&ws, cx, ShapeHandle::Vertex(2));
    drag(&ws, cx, v, (1600., 1600.));
    let Shape::Polygon { points } = obstacle(&ws, cx) else {
        panic!()
    };
    assert_eq!(points[2], vec2(1600., 1600.));
}

#[gpui::test]
fn measure_with_two_clicks(cx: &mut TestAppContext) {
    let (ws, cx) = setup(cx);
    cx.simulate_keystrokes("m");
    click(&ws, cx, 500., 500.);
    // Still measuring; the end follows the pointer.
    let p = at(&ws, cx, 900., 800.);
    cx.simulate_mouse_move(p, None, Modifiers::none());
    ws.read_with(cx, |w, _| {
        assert_eq!(w.pending, Some(Pending::Measure));
        assert_eq!(w.measure, Some((vec2(500., 500.), vec2(900., 800.))));
    });
    click(&ws, cx, 900., 800.);
    ws.read_with(cx, |w, _| {
        assert_eq!(w.pending, None);
        let (a, b) = w.measure.expect("kept after finishing");
        assert_eq!(a.distance(b), 500.);
    });
    // Moving afterwards doesn't change the finished measurement.
    let p = at(&ws, cx, 2000., 1500.);
    cx.simulate_mouse_move(p, None, Modifiers::none());
    ws.read_with(cx, |w, _| {
        assert_eq!(w.measure, Some((vec2(500., 500.), vec2(900., 800.))))
    });
}

#[gpui::test]
fn polygon_rotation_knob_turns_with_the_polygon(cx: &mut TestAppContext) {
    use crate::ui::canvas::ShapeHandle;
    let (ws, cx) = setup(cx);
    let square = vec![
        vec2(1000., 1000.),
        vec2(1400., 1000.),
        vec2(1400., 1400.),
        vec2(1000., 1400.),
    ];
    set_obstacle(&ws, cx, Shape::Polygon { points: square });
    let before = shape_handle_at(&ws, cx, ShapeHandle::Rotate);
    // First edge is the bottom one: the knob starts below the centre.
    assert!(
        before.1 < 1000. && (before.0 - 1200.).abs() < 1.,
        "{before:?}"
    );

    // Drag it round to the right of the centre: a quarter turn.
    drag(&ws, cx, before, (1900., 1200.));
    let after = shape_handle_at(&ws, cx, ShapeHandle::Rotate);
    assert!(
        after.0 > 1400. && (after.1 - 1200.).abs() < 1.,
        "knob followed the rotation: {after:?}"
    );
    let Shape::Polygon { points } = obstacle(&ws, cx) else {
        panic!()
    };
    assert!(points[0].distance(vec2(1400., 1000.)) < 1., "{points:?}");
}

#[gpui::test]
fn hidden_shapes_cannot_be_clicked_and_groups_toggle_together(cx: &mut TestAppContext) {
    let (ws, cx) = setup(cx);
    ws.update(cx, |w, cx| {
        for (k, x) in [500., 1500.].into_iter().enumerate() {
            w.doc.map.regions.push(crate::model::Region {
                name: format!("R{k}"),
                color: crate::model::RegionColor::Blue,
                shape: Shape::Circle {
                    center: vec2(x, 1000.),
                    radius: 200.,
                },
                hidden: false,
                snap: true,
            });
        }
        w.changed(cx);
    });

    ws.update(cx, |w, cx| w.toggle_hidden(Selection::Region(0), cx));
    click(&ws, cx, 500., 1000.);
    assert_eq!(ws.read_with(cx, |w, _| w.selection), Selection::None);
    click(&ws, cx, 1500., 1000.);
    assert_eq!(ws.read_with(cx, |w, _| w.selection), Selection::Region(1));

    // One visible: the group hides all; then shows all.
    let hidden = |ws: &Entity<Workspace>, cx: &mut VisualTestContext| {
        ws.read_with(cx, |w, _| {
            w.doc
                .map
                .regions
                .iter()
                .map(|r| r.hidden)
                .collect::<Vec<_>>()
        })
    };
    ws.update(cx, |w, cx| {
        w.toggle_group_hidden(super::panels::Group::Regions, cx)
    });
    assert_eq!(hidden(&ws, cx), [true, true]);
    ws.update(cx, |w, cx| {
        w.toggle_group_hidden(super::panels::Group::Regions, cx)
    });
    assert_eq!(hidden(&ws, cx), [false, false]);

    // Visibility changes are undoable.
    cx.simulate_keystrokes("secondary-z");
    assert_eq!(hidden(&ws, cx), [true, true]);
}

#[gpui::test]
fn side_docks_collapse_and_reopen(cx: &mut TestAppContext) {
    let (ws, cx) = setup(cx);
    let canvas_width = |ws: &Entity<Workspace>, cx: &mut VisualTestContext| {
        for _ in 0..2 {
            cx.update(|window, _| window.refresh());
            cx.run_until_parked();
        }
        ws.read_with(cx, |w, _| w.canvas_bounds.get().unwrap().size.width)
    };
    let open = canvas_width(&ws, cx);

    cx.simulate_keystrokes("secondary-b");
    let left_closed = canvas_width(&ws, cx);
    assert!(left_closed > open);
    ws.read_with(cx, |w, _| {
        assert!(!w.layout.is_open(Side::Left));
        assert_eq!(
            w.layout.left.panels,
            [PanelId::Outline, PanelId::Selected],
            "panels stay assigned"
        );
    });

    cx.simulate_keystrokes("secondary-alt-b");
    assert!(canvas_width(&ws, cx) > left_closed);

    cx.simulate_keystrokes("secondary-b secondary-alt-b");
    assert_eq!(canvas_width(&ws, cx), open);
}

/// One region spanning x 1000..1400, y 300..700; region snap on with `gap`.
/// The robot is 300 long and 250 wide.
fn region_snap_setup(ws: &Entity<Workspace>, cx: &mut VisualTestContext, gap: f64) {
    ws.update(cx, |w, cx| {
        w.doc.robot = crate::geom::Robot {
            length: 300.,
            width: 250.,
            offset: crate::geom::Vec2::ZERO,
            margin: 0.,
        };
        w.doc.map.regions = vec![crate::model::Region {
            name: "Stock".into(),
            color: crate::model::RegionColor::Blue,
            hidden: false,
            snap: true,
            shape: Shape::Rect {
                center: vec2(1200., 500.),
                size: vec2(400., 400.),
                rotation: 0.,
            },
        }];
        w.region_snap = true;
        w.region_snap_margin = gap;
        w.refresh(cx);
    });
    cx.run_until_parked();
}

fn click_with(ws: &Entity<Workspace>, cx: &mut VisualTestContext, x: f64, y: f64, m: Modifiers) {
    let p = at(ws, cx, x, y);
    cx.simulate_mouse_move(p, None, m);
    cx.simulate_click(p, m);
    cx.run_until_parked();
}

/// Distance from the robot's footprint at waypoint `i` to region 0.
fn gap_at(ws: &Entity<Workspace>, cx: &mut VisualTestContext, i: usize) -> f64 {
    ws.read_with(cx, |w, _| {
        let pose = w.doc.paths[0].poses()[i];
        crate::geom::collision::shape_clearance(
            &w.doc.robot.corners(pose),
            &w.doc.map.regions[0].shape,
        )
    })
}

/// Final pose of path 0.
fn end_pose(ws: &Entity<Workspace>, cx: &mut VisualTestContext) -> crate::geom::Pose {
    ws.read_with(cx, |w, _| w.doc.paths[0].end_pose())
}

fn last_is_turn_in_place(ws: &Entity<Workspace>, cx: &mut VisualTestContext) -> bool {
    ws.read_with(cx, |w, _| {
        w.doc.paths[0]
            .segments
            .last()
            .is_some_and(|s| s.is_in_place())
    })
}

#[gpui::test]
fn waypoints_snap_the_robot_flush_against_regions(cx: &mut TestAppContext) {
    let (ws, cx) = setup(cx);
    region_snap_setup(&ws, cx, 20.);

    cx.simulate_keystrokes("p");
    click(&ws, cx, 300., 480.); // start, far from the region
    // Driving straight at the left edge (x = 1000): already flush, the front
    // stops 20 mm short of it, so the centre is at 1000 - 20 - 150. No turn.
    click(&ws, cx, 822., 480.);
    cx.simulate_keystrokes("enter");
    let end = end_pose(&ws, cx);
    assert!(
        (end.x - 830.).abs() < 0.01 && (end.y - 480.).abs() < 0.01 && end.theta.abs() < 1e-6,
        "{end:?}"
    );
    assert!(!last_is_turn_in_place(&ws, cx));
    let last = ws.read_with(cx, |w, _| w.doc.paths[0].segments.len());
    assert!((gap_at(&ws, cx, last) - 20.).abs() < 0.01);

    // Dragging it below the region: the robot arrives tilted, so a turn in
    // place lays its side flat on the bottom edge (y = 300), 20 mm off:
    // centre at 300 - 20 - 125, heading along the edge.
    drag(&ws, cx, (830., 480.), (1200., 160.));
    assert!(last_is_turn_in_place(&ws, cx));
    let end = end_pose(&ws, cx);
    assert!(
        (end.y - 155.).abs() < 0.01 && end.theta.abs() < 1e-6,
        "{end:?}"
    );
    let last = ws.read_with(cx, |w, _| w.doc.paths[0].segments.len());
    assert!(
        (gap_at(&ws, cx, last) - 20.).abs() < 0.01,
        "{}",
        gap_at(&ws, cx, last)
    );
}

#[gpui::test]
fn snapping_turns_to_the_closest_side(cx: &mut TestAppContext) {
    let (ws, cx) = setup(cx);
    region_snap_setup(&ws, cx, 20.);

    cx.simulate_keystrokes("p");
    click(&ws, cx, 700., 100.);
    // Arriving at ~68° next to the left edge: turning to 90° (22°) beats
    // turning to 0°, so the right side lies against the edge: x = 1000 - 20 - 125.
    click(&ws, cx, 850., 480.);
    cx.simulate_keystrokes("enter");
    assert!(last_is_turn_in_place(&ws, cx));
    let end = end_pose(&ws, cx);
    assert!(
        (end.x - 855.).abs() < 0.01 && (end.theta.to_degrees() - 90.).abs() < 1e-6,
        "{end:?}"
    );
}

#[gpui::test]
fn dragging_away_removes_the_lining_up_turn(cx: &mut TestAppContext) {
    let (ws, cx) = setup(cx);
    region_snap_setup(&ws, cx, 20.);
    cx.simulate_keystrokes("p");
    click(&ws, cx, 300., 100.);
    click(&ws, cx, 600., 100.);
    cx.simulate_keystrokes("enter");
    let segments = ws.read_with(cx, |w, _| w.doc.paths[0].segments.len());

    // One drag: close to the region (snaps and turns), then far away again.
    let (a, near, far) = (
        at(&ws, cx, 600., 100.),
        at(&ws, cx, 1200., 160.),
        at(&ws, cx, 2000., 1500.),
    );
    cx.simulate_mouse_move(a, None, Modifiers::none());
    cx.simulate_mouse_down(a, MouseButton::Left, Modifiers::none());
    for p in [near, near, far] {
        cx.simulate_mouse_move(p, MouseButton::Left, Modifiers::none());
    }
    cx.run_until_parked();
    assert!(!last_is_turn_in_place(&ws, cx));
    cx.simulate_mouse_up(far, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    assert_eq!(
        ws.read_with(cx, |w, _| w.doc.paths[0].segments.len()),
        segments
    );
}

#[gpui::test]
fn measure_snaps_to_regions_and_alt_or_toggle_bypass_it(cx: &mut TestAppContext) {
    let (ws, cx) = setup(cx);
    region_snap_setup(&ws, cx, 20.);

    // Measurements snap to the region's own corners.
    cx.simulate_keystrokes("m");
    click(&ws, cx, 1006., 704.); // near the corner (1000, 700)
    click(&ws, cx, 1396., 693.); // near the corner (1400, 700)
    let (a, b) = ws.read_with(cx, |w, _| w.measure.unwrap());
    assert_eq!((a, b), (vec2(1000., 700.), vec2(1400., 700.)));

    // Alt skips region snap and grid snap alike.
    cx.simulate_keystrokes("m");
    click_with(
        &ws,
        cx,
        1006.,
        704.,
        Modifiers {
            alt: true,
            ..Default::default()
        },
    );
    let (a, _) = ws.read_with(cx, |w, _| w.measure.unwrap());
    assert!(a.distance(vec2(1006., 704.)) < 2., "{a:?}");
    cx.simulate_keystrokes("escape");

    // With the toggle off it's plain grid snap again.
    ws.update(cx, |w, _| w.region_snap = false);
    cx.simulate_keystrokes("m");
    click(&ws, cx, 1006., 704.);
    let (a, _) = ws.read_with(cx, |w, _| w.measure.unwrap());
    assert_eq!(a, vec2(1010., 700.));
}

#[gpui::test]
fn snapping_lies_flat_against_a_diagonal_edge(cx: &mut TestAppContext) {
    let (ws, cx) = setup(cx);
    region_snap_setup(&ws, cx, 20.);
    // Turn the region 45°.
    ws.update(cx, |w, cx| {
        w.doc.map.regions[0].shape = Shape::Rect {
            center: vec2(1500., 1000.),
            size: vec2(400., 200.),
            rotation: -std::f64::consts::FRAC_PI_4,
        };
        w.refresh(cx);
    });
    cx.run_until_parked();

    cx.simulate_keystrokes("p");
    click(&ws, cx, 600., 1000.);
    // Off the region's upper-right long side (100 mm from its centre), where
    // the robot's back touches once it turns to 45° (a 35° turn, the smallest).
    let n = vec2(1., 1.).normalized();
    let near = vec2(1500., 1000.) + n * (100. + 20. + 150.);
    click(&ws, cx, near.x + 5., near.y - 4.);
    cx.simulate_keystrokes("enter");

    let end = end_pose(&ws, cx);
    // Some side is flat against the 45° edge: the heading is a multiple of 45° off the axes.
    let rem = end.theta.to_degrees().rem_euclid(90.);
    assert!(
        (rem - 45.).abs() < 1e-6,
        "heading {}",
        end.theta.to_degrees()
    );
    let last = ws.read_with(cx, |w, _| w.doc.paths[0].segments.len());
    assert!(
        (gap_at(&ws, cx, last) - 20.).abs() < 0.01,
        "{}",
        gap_at(&ws, cx, last)
    );
}

#[gpui::test]
fn per_item_snap_toggles_and_obstacles(cx: &mut TestAppContext) {
    let (ws, cx) = setup(cx);
    region_snap_setup(&ws, cx, 20.);
    // Snapping off for the region: the waypoint stays on the grid.
    ws.update(cx, |w, cx| w.toggle_snap(Selection::Region(0), cx));
    cx.simulate_keystrokes("p");
    click(&ws, cx, 300., 480.);
    click(&ws, cx, 822., 480.);
    cx.simulate_keystrokes("enter");
    assert_eq!(end_pose(&ws, cx).pos(), vec2(820., 480.));

    // The same shape as an obstacle snaps (obstacles take part too).
    ws.update(cx, |w, cx| {
        let shape = w.doc.map.regions[0].shape.clone();
        w.doc.map.regions.clear();
        w.doc.map.obstacles = vec![crate::model::Obstacle {
            name: "Box".into(),
            hidden: false,
            snap: true,
            shape,
        }];
        w.doc.paths.clear();
        w.active_path = None;
        w.refresh(cx);
    });
    cx.simulate_keystrokes("p");
    click(&ws, cx, 300., 480.);
    click(&ws, cx, 822., 480.);
    cx.simulate_keystrokes("enter");
    assert!(
        (end_pose(&ws, cx).x - 830.).abs() < 0.01,
        "{:?}",
        end_pose(&ws, cx)
    );
}

#[gpui::test]
fn up_turns_another_side_to_the_region(cx: &mut TestAppContext) {
    let (ws, cx) = setup(cx);
    region_snap_setup(&ws, cx, 20.);
    cx.simulate_keystrokes("p");
    click(&ws, cx, 300., 480.);
    // Hovering next to the left edge snaps the front against it…
    let p = at(&ws, cx, 840., 480.);
    cx.simulate_mouse_move(p, None, Modifiers::none());
    // …and Up turns it a quarter: at 90° the robot faces +y, so its right
    // side is against the edge instead.
    cx.simulate_keystrokes("up");
    assert_eq!(ws.read_with(cx, |w, _| w.snap_side), 1);
    cx.simulate_click(p, Modifiers::none());
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");

    let end = end_pose(&ws, cx);
    // Side (half the 250 width) 20 mm from the edge: x = 1000 - 20 - 125.
    assert!(
        (end.x - 855.).abs() < 0.01 && (end.theta.to_degrees() - 90.).abs() < 1e-6,
        "{end:?}"
    );
    assert_eq!(
        ws.read_with(cx, |w, _| w.snap_side),
        0,
        "reset after the waypoint"
    );

    // Away from regions, Up does nothing.
    let far = at(&ws, cx, 2500., 1800.);
    cx.simulate_mouse_move(far, None, Modifiers::none());
    cx.simulate_keystrokes("up");
    assert_eq!(ws.read_with(cx, |w, _| w.snap_side), 0);
}

#[gpui::test]
fn snapped_robot_centres_on_the_edge_only_when_aimed_at(cx: &mut TestAppContext) {
    let (ws, cx) = setup(cx);
    region_snap_setup(&ws, cx, 20.); // left edge x = 1000, y 300..700: midpoint (1000, 500)
    let reach = ws.read_with(cx, |w, _| super::mouse::CENTER_CAPTURE_PX / w.view.zoom);

    cx.simulate_keystrokes("p");
    click(&ws, cx, 300., 500.);
    // Against the left edge, slightly off its middle: pulled onto the middle.
    click(&ws, cx, 828., 500. + reach * 0.5);
    let end = end_pose(&ws, cx);
    assert!(
        (end.x - 830.).abs() < 0.01 && (end.y - 500.).abs() < 1e-6,
        "{end:?}"
    );

    cx.simulate_keystrokes("enter");

    // A new path arriving further along the edge: it stays there instead of centring.
    let y = 500. + reach * 1.5;
    cx.simulate_keystrokes("p");
    click(&ws, cx, 300., y);
    click(&ws, cx, 828., y);
    cx.simulate_keystrokes("enter");
    let end = ws.read_with(cx, |w, _| w.doc.paths[1].end_pose());
    assert!(
        (end.x - 830.).abs() < 0.01 && (end.y - y).abs() < 0.05,
        "{end:?}"
    );
}

#[gpui::test]
fn panels_fold_to_their_header(cx: &mut TestAppContext) {
    let (ws, cx) = setup(cx);
    ws.update(cx, |w, cx| w.toggle_panel_folded(PanelId::Environment, cx));
    for _ in 0..2 {
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
    }
    ws.read_with(cx, |w, _| {
        assert!(w.layout.is_folded(PanelId::Environment));
        assert_eq!(
            w.layout.right.panels.len(),
            3,
            "folding keeps the panel in its dock"
        );
    });
    ws.update(cx, |w, cx| w.toggle_panel_folded(PanelId::Environment, cx));
    ws.read_with(cx, |w, _| {
        assert!(!w.layout.is_folded(PanelId::Environment))
    });
}

#[gpui::test]
fn the_region_snap_button_cycles_through_gaps_then_off(cx: &mut TestAppContext) {
    let (ws, cx) = setup(cx);
    ws.read_with(cx, |w, _| assert!(!w.region_snap));
    let mut seen = Vec::new();
    for _ in 0..REGION_GAPS.len() + 1 {
        ws.update(cx, |w, cx| w.cycle_region_snap(cx));
        seen.push(ws.read_with(cx, |w, _| w.region_snap.then_some(w.region_snap_margin)));
    }
    assert_eq!(
        seen,
        [Some(0.), Some(10.), Some(25.), Some(50.), Some(100.), None]
    );
}

#[gpui::test]
fn right_and_middle_drag_pan_the_view(cx: &mut TestAppContext) {
    let (ws, cx) = setup(cx);
    for button in [MouseButton::Right, MouseButton::Middle] {
        let before = ws.read_with(cx, |w, _| w.view.pan);
        let a = at(&ws, cx, 1500., 1000.);
        let b = point(a.x + px(80.), a.y + px(40.));
        cx.simulate_mouse_move(a, None, Modifiers::none());
        cx.simulate_mouse_down(a, button, Modifiers::none());
        for i in 1..=4 {
            let t = i as f32 / 4.;
            cx.simulate_mouse_move(
                point(a.x + (b.x - a.x) * t, a.y + (b.y - a.y) * t),
                button,
                Modifiers::none(),
            );
        }
        cx.simulate_mouse_up(b, button, Modifiers::none());
        cx.run_until_parked();
        let after = ws.read_with(cx, |w, _| w.view.pan);
        assert!(
            (after - before - vec2(80., 40.)).length() < 1e-3,
            "{button:?}: {before:?} -> {after:?}"
        );
    }
}

/// Table position of handle `h` on path `path`.
fn handle_at(
    ws: &Entity<Workspace>,
    cx: &mut VisualTestContext,
    path: usize,
    h: crate::ui::canvas::Handle,
) -> (f64, f64) {
    ws.read_with(cx, |w, _| {
        let x = w.xform().expect("view is fitted");
        let handles = crate::ui::canvas::handles(&w.doc.paths[path], &x);
        let (_, p, _) = handles
            .into_iter()
            .find(|(k, _, _)| *k == h)
            .expect("handle shown");
        let p = x.to_world(p);
        (p.x, p.y)
    })
}

#[gpui::test]
fn hermite_end_strength_and_rotation_are_separate_handles(cx: &mut TestAppContext) {
    use crate::ui::canvas::Handle;
    let (ws, cx) = setup(cx);
    cx.simulate_keystrokes("p");
    click(&ws, cx, 500., 1000.);
    set_seg_tool(&ws, cx, SegTool::Hermite);
    click(&ws, cx, 1500., 1000.);
    cx.simulate_keystrokes("enter");
    let end = |ws: &Entity<Workspace>, cx: &mut VisualTestContext| {
        ws.read_with(cx, |w, _| match w.doc.paths[0].segments[0].kind {
            SegmentKind::Hermite { to, t1, .. } => (to.theta, t1),
            _ => panic!("not a hermite"),
        })
    };
    let (theta0, t1_0) = end(&ws, cx);

    // Pulling the tangent knob back and to the side only lengthens it.
    let (tx, ty) = handle_at(&ws, cx, 0, Handle::Tangent1(0));
    drag(&ws, cx, (tx, ty), (tx - 100., ty + 300.));
    let (theta1, t1_1) = end(&ws, cx);
    assert!(
        (theta1 - theta0).abs() < 1e-9,
        "heading kept: {theta0} -> {theta1}"
    );
    assert!(
        (t1_1 - (t1_0 + 300.)).abs() < 1e-3,
        "strength {t1_0} -> {t1_1}"
    );

    // The rotation knob turns the end and keeps the strength.
    let (rx, ry) = handle_at(&ws, cx, 0, Handle::EndHeading(0));
    let r = ((rx - 1500.).powi(2) + (ry - 1000.).powi(2)).sqrt();
    drag(&ws, cx, (rx, ry), (1500. - r, 1000.));
    let (theta2, t1_2) = end(&ws, cx);
    assert!((t1_2 - t1_1).abs() < 1e-9);
    assert!(
        crate::geom::vec::wrap_angle(theta2 - theta0 - std::f64::consts::FRAC_PI_2).abs() < 1e-4,
        "{theta2}"
    );
}

#[gpui::test]
fn start_and_turn_rotation_knobs_work_like_the_hermite_one(cx: &mut TestAppContext) {
    use crate::ui::canvas::Handle;
    use std::f64::consts::FRAC_PI_2;
    let (ws, cx) = setup(cx);
    cx.simulate_keystrokes("p");
    click(&ws, cx, 500., 1000.);
    click(&ws, cx, 1500., 1000.);
    set_seg_tool(&ws, cx, SegTool::TurnInPlace);
    click(&ws, cx, 1500., 1500.); // turn to face +y
    cx.simulate_keystrokes("enter");

    // Each knob sits to the left of its heading; dragging it a quarter turn
    // further turns the heading a quarter turn.
    let quarter = |ws: &Entity<Workspace>,
                   cx: &mut VisualTestContext,
                   h: Handle,
                   (cx0, cy0): (f64, f64),
                   theta: f64| {
        let (kx, ky) = handle_at(ws, cx, 0, h);
        let r = ((kx - cx0).powi(2) + (ky - cy0).powi(2)).sqrt();
        let knob = theta + FRAC_PI_2;
        assert!(
            (kx - cx0 - r * knob.cos()).abs() < 1. && (ky - cy0 - r * knob.sin()).abs() < 1.,
            "{h:?} beside heading"
        );
        drag(
            ws,
            cx,
            (kx, ky),
            (
                cx0 + r * (knob + FRAC_PI_2).cos(),
                cy0 + r * (knob + FRAC_PI_2).sin(),
            ),
        );
    };

    quarter(&ws, cx, Handle::StartHeading, (500., 1000.), 0.);
    ws.read_with(cx, |w, _| {
        assert!((w.doc.paths[0].start.theta - FRAC_PI_2).abs() < 1e-4)
    });

    let turn_end = ws.read_with(cx, |w, _| w.doc.paths[0].poses()[2].theta);
    let turn_pos = ws.read_with(cx, |w, _| w.doc.paths[0].poses()[2].pos());
    quarter(
        &ws,
        cx,
        Handle::TurnKnob(1),
        (turn_pos.x, turn_pos.y),
        turn_end,
    );
    ws.read_with(cx, |w, _| {
        let theta = w.doc.paths[0].poses()[2].theta;
        assert!(
            crate::geom::vec::wrap_angle(theta - turn_end - FRAC_PI_2).abs() < 1e-4,
            "{turn_end} -> {theta}"
        );
    });
}

#[gpui::test]
fn hidden_regions_still_snap(cx: &mut TestAppContext) {
    let (ws, cx) = setup(cx);
    region_snap_setup(&ws, cx, 20.);
    ws.update(cx, |w, cx| w.toggle_hidden(Selection::Region(0), cx));
    assert!(ws.read_with(cx, |w, _| w.doc.map.regions[0].hidden));

    // As in `waypoints_snap_the_robot_flush_against_regions`.
    cx.simulate_keystrokes("p");
    click(&ws, cx, 300., 480.);
    click(&ws, cx, 822., 480.);
    cx.simulate_keystrokes("enter");
    let end = end_pose(&ws, cx);
    assert!(
        (end.x - 830.).abs() < 0.01 && (end.y - 480.).abs() < 0.01,
        "{end:?}"
    );

    // Turning snapping off for it still stops it.
    ws.update(cx, |w, cx| {
        w.doc.map.regions[0].snap = false;
        w.refresh(cx);
    });
    cx.simulate_keystrokes("p");
    click(&ws, cx, 300., 480.);
    click(&ws, cx, 822., 480.);
    cx.simulate_keystrokes("enter");
    let end = ws.read_with(cx, |w, _| w.doc.paths[1].end_pose());
    assert!((end.x - 820.).abs() < 0.01, "grid snap only: {end:?}");
}

#[gpui::test]
fn capek_export_shows_code_to_copy(cx: &mut TestAppContext) {
    let (ws, cx) = setup(cx);
    cx.simulate_keystrokes("p");
    click(&ws, cx, 300., 300.);
    click(&ws, cx, 800., 300.);
    cx.simulate_keystrokes("enter");
    ws.update(cx, |w, _| {
        w.export_format = crate::export::EXPORTERS
            .iter()
            .position(|e| e.name() == "Capek")
            .unwrap();
    });

    cx.simulate_keystrokes("secondary-e");
    let code = ws.read_with(cx, |w, _| w.export_code.as_ref().map(|d| d.code.clone()));
    let code = code.expect("the export dialog is open");
    assert!(code.contains("r.drive.follow"), "{code}");
    let clipboard = |cx: &mut VisualTestContext| cx.read_from_clipboard().and_then(|c| c.text());

    // Nothing selected: copy takes everything.
    cx.simulate_keystrokes("secondary-c");
    assert_eq!(clipboard(cx).as_deref(), Some(code.as_ref()));

    // A selection (made backwards) copies just that.
    ws.update(cx, |w, _| {
        let d = w.export_code.as_mut().unwrap();
        (d.anchor, d.head) = (7, 2);
    });
    cx.simulate_keystrokes("secondary-c");
    assert_eq!(clipboard(cx).as_deref(), Some(&code[2..7]));

    // Dragging across the text selects from where it was pressed.
    let b = cx
        .debug_bounds("export-code-text")
        .expect("dialog text drawn");
    let from = point(b.origin.x + px(14.), b.origin.y + px(14.));
    cx.simulate_mouse_move(from, None, Modifiers::none());
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(
        from + point(px(60.), px(0.)),
        MouseButton::Left,
        Modifiers::none(),
    );
    cx.simulate_mouse_up(
        from + point(px(60.), px(0.)),
        MouseButton::Left,
        Modifiers::none(),
    );
    cx.run_until_parked();
    let selected = ws.read_with(cx, |w, _| w.export_code.as_ref().unwrap().selection());
    assert!(selected.start < 3 && selected.len() > 3, "{selected:?}");

    // The Copy button still copies everything.
    ws.update(cx, |w, cx| w.copy_export_code(true, cx));
    assert_eq!(clipboard(cx).as_deref(), Some(code.as_ref()));

    cx.simulate_keystrokes("secondary-a");
    let selected = ws.read_with(cx, |w, _| w.export_code.as_ref().unwrap().selection());
    assert_eq!(selected, 0..code.len());

    cx.simulate_keystrokes("escape");
    assert!(ws.read_with(cx, |w, _| w.export_code.is_none()));

    // Undo behind the dialog closes it (its code would be stale) and gives
    // the keys back to the canvas.
    cx.simulate_keystrokes("secondary-e");
    cx.simulate_keystrokes("secondary-z");
    assert!(ws.read_with(cx, |w, _| w.export_code.is_none()));
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    cx.simulate_keystrokes("p");
    assert!(ws.read_with(cx, |w, _| w.pending.is_some()));
}
