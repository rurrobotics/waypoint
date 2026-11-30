//! The side panels: what's selected, the outline of everything on the table,
//! and the general settings (robot, environment, project) in tabs.

use gpui::{
    Context, CursorStyle, Div, EntityId, FontWeight, HighlightStyle, MouseButton, MouseDownEvent,
    MouseMoveEvent, Pixels, Point, SharedString, Stateful, StyledText, TextLayout, Window,
    anchored, auto, canvas, deferred, div, point, prelude::*, px, relative,
};

use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;

use super::{
    Cancel, CopyCode, Drag, Export, OpenProject, SaveProject, SaveProjectAs, SelectAllCode,
    Workspace,
};
use crate::assets::Icon;
use crate::export::EXPORTERS;
use crate::geom::{SegmentKind, Shape};
use crate::model::{Origin, template};
use crate::theme::{FONT_MONO, FONT_SANS, RADIUS, Theme, alpha};
use crate::ui::canvas::{self, Selection};
use crate::ui::dock::{PanelId, Side, allocate};
use crate::ui::fields::Field;
use crate::ui::widgets::{
    button_icon, chip, icon, icon_button, label, primary_button, section, section_title, tooltip,
};

/// Height of a panel header.
const HEADER_H: f32 = 32.;
/// Bottom padding under a panel's content.
const BODY_PAD_BOTTOM: f32 = 12.;

/// Sizes measured while painting, used by the next frame's layout: how tall
/// each panel's content is, and how tall each dock is.
#[derive(Default)]
pub(super) struct Metrics {
    content: HashMap<PanelId, f32>,
    dock: [f32; 2],
}

/// Where a panel sits in its dock.
struct Slot {
    /// Its share of the dock; `None` when folded.
    share: Option<f32>,
    /// Its height in px once the dock has been measured.
    height: Option<f32>,
    top_border: bool,
    bottom_border: bool,
}

/// An invisible element covering its parent that reports the parent's height.
fn measure(
    metrics: &Rc<RefCell<Metrics>>,
    view: EntityId,
    set: impl Fn(&mut Metrics, f32) -> bool + 'static,
) -> impl IntoElement {
    let metrics = metrics.clone();
    canvas(
        move |bounds, _, cx| {
            if set(&mut metrics.borrow_mut(), f32::from(bounds.size.height)) {
                cx.notify(view);
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .size_full()
}

/// Outline groups that can be collapsed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Group {
    Paths,
    Obstacles,
    Regions,
}

/// Payload while a panel header is being dragged.
#[derive(Clone, Copy)]
pub struct DraggedPanel(PanelId);

/// Floating chip that follows the cursor while dragging a panel.
pub struct DragPreview(SharedString);

impl Render for DragPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = Theme::get(cx);
        // A drag preview is its own view: it doesn't inherit the workspace
        // font, and with system fonts hidden gpui would panic resolving
        // `.SystemUIFont` for the label.
        div()
            .font_family(FONT_SANS)
            .flex()
            .items_center()
            .gap_1()
            .px_2()
            .h(px(28.))
            .rounded(RADIUS)
            .bg(t.bg)
            .border_1()
            .border_color(t.accent)
            .shadow_md()
            .text_size(px(12.))
            .child(icon(Icon::Grip, 14., t.muted))
            .child(self.0.clone())
    }
}

fn shape_icon(s: &Shape) -> Icon {
    match s {
        Shape::Rect { .. } => Icon::Square,
        Shape::Circle { .. } => Icon::Circle,
        Shape::Polygon { .. } => Icon::Pentagon,
    }
}

/// Short description of the segment ending at waypoint `index`.
fn waypoint_label(path: &crate::geom::Path, index: usize) -> String {
    let Some(seg) = index.checked_sub(1).and_then(|i| path.segments.get(i)) else {
        return "Start".into();
    };
    let rev = if seg.reverse { " ←" } else { "" };
    match seg.kind {
        SegmentKind::Straight { .. } => format!("Straight{rev}"),
        SegmentKind::Turn { angle, .. } if seg.is_in_place() => {
            format!("Turn {:.0}°", angle.to_degrees())
        }
        SegmentKind::Turn { angle, radius, .. } => {
            format!(
                "Arc {:.0}° r{}{rev}",
                angle.to_degrees(),
                canvas::format_mm(radius)
            )
        }
        SegmentKind::Hermite { .. } => format!("Hermite{rev}"),
    }
}

/// Small eye toggle for outline rows and group headers. Visible items only show
/// it while hovering `group`; hidden ones always do, crossed out.
fn eye_toggle(
    id: SharedString,
    hidden: bool,
    group: &'static str,
    tip: &str,
    t: &Theme,
) -> Stateful<Div> {
    let t = *t;
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(22.))
        .rounded(RADIUS)
        .when(!hidden, |d| {
            d.opacity(0.).group_hover(group, |s| s.opacity(1.))
        })
        .hover(move |s| s.bg(t.elevated))
        .tooltip(tooltip(tip.to_string()))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(icon(
            if hidden { Icon::EyeOff } else { Icon::Eye },
            13.,
            t.muted,
        ))
}

/// Magnet toggle for obstacle and region rows: shown while hovering `group`
/// when snapping is on, always (struck through) when it's off.
fn snap_toggle(id: SharedString, on: bool, group: &'static str, t: &Theme) -> Stateful<Div> {
    let t = *t;
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(22.))
        .rounded(RADIUS)
        .when(on, |d| d.opacity(0.).group_hover(group, |s| s.opacity(1.)))
        .hover(move |s| s.bg(t.elevated))
        .tooltip(tooltip(if on {
            "Snapping on — click to turn off"
        } else {
            "Snapping off — click to turn on"
        }))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(icon(
            if on { Icon::Magnet } else { Icon::MagnetOff },
            13.,
            t.muted,
        ))
}

/// What an outline row shows and selects.
struct Row {
    id: SharedString,
    lead: Div,
    name: String,
    detail: String,
    selects: Selection,
    depth: usize,
}

/// The export dialog: code to copy, with a text selection.
pub(super) struct CodeDialog {
    pub name: &'static str,
    pub code: SharedString,
    /// Byte offsets where the selection started and where it ends now.
    pub anchor: usize,
    pub head: usize,
    pub selecting: bool,
}

impl CodeDialog {
    pub fn selection(&self) -> Range<usize> {
        self.anchor.min(self.head)..self.anchor.max(self.head)
    }

    fn index_at(&self, layout: &TextLayout, position: Point<Pixels>) -> usize {
        let i = layout.index_for_position(position).unwrap_or_else(|i| i);
        self.code.floor_char_boundary(i)
    }
}

impl Workspace {
    /// Modal with the exported code, for formats that are pasted rather than
    /// saved (`Exporter::shows_code`). Drag to select; Copy copies everything.
    pub(super) fn render_export_code(
        &self,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let dialog = self.export_code.as_ref()?;
        let selection = dialog.selection();
        let text = StyledText::new(dialog.code.clone()).with_highlights(
            (!selection.is_empty()).then(|| {
                (
                    selection,
                    HighlightStyle {
                        background_color: Some(alpha(t.accent, 0.35)),
                        ..Default::default()
                    },
                )
            }),
        );
        let layout = text.layout().clone();
        let move_layout = layout.clone();
        let card = div()
            .id("export-code")
            .flex()
            .flex_col()
            .w(px(760.))
            .max_w_full()
            .max_h(relative(0.85))
            .rounded(RADIUS)
            .bg(t.bg)
            .text_color(t.fg)
            .border_1()
            .border_color(t.border)
            .shadow_lg()
            // Clicks inside must not reach the backdrop, which closes.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py_2()
                    .border_b_1()
                    .border_color(t.border)
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(format!("{} code", dialog.name)),
                    )
                    .child(
                        primary_button("export-code-copy", Some(Icon::Copy), "Copy", t).on_click(
                            cx.listener(|this, _, _, cx| this.copy_export_code(true, cx)),
                        ),
                    )
                    .child(
                        icon_button("export-code-close", Icon::Close, "Close (Esc)", false, t)
                            .on_click(cx.listener(|this, _, w, cx| this.close_export_code(w, cx))),
                    ),
            )
            .child(
                div()
                    .id("export-code-text")
                    .debug_selector(|| "export-code-text".into())
                    .flex_1()
                    .min_h_0()
                    .overflow_scroll()
                    .p_3()
                    .bg(t.elevated)
                    .font_family(FONT_MONO)
                    .text_size(px(12.))
                    .whitespace_nowrap()
                    .cursor(CursorStyle::IBeam)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                            if let Some(d) = &mut this.export_code {
                                let i = d.index_at(&layout, e.position);
                                d.head = i;
                                if !e.modifiers.shift {
                                    d.anchor = i;
                                }
                                d.selecting = true;
                                cx.notify();
                            }
                        }),
                    )
                    .child(text),
            );
        Some(
            deferred(
                div()
                    .id("export-code-backdrop")
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .p_4()
                    .bg(alpha(t.canvas, 0.6))
                    .occlude()
                    .track_focus(&self.code_focus)
                    .key_context("ExportCode")
                    .on_action(cx.listener(|this, _: &Cancel, w, cx| this.close_export_code(w, cx)))
                    .on_action(
                        cx.listener(|this, _: &CopyCode, _, cx| this.copy_export_code(false, cx)),
                    )
                    .on_action(cx.listener(|this, _: &SelectAllCode, _, cx| {
                        if let Some(d) = &mut this.export_code {
                            d.anchor = 0;
                            d.head = d.code.len();
                            cx.notify();
                        }
                    }))
                    // On the backdrop, so a drag keeps selecting outside the text.
                    .on_mouse_move(cx.listener(move |this, e: &MouseMoveEvent, _, cx| {
                        if let Some(d) = &mut this.export_code
                            && d.selecting
                            && e.dragging()
                        {
                            d.head = d.index_at(&move_layout, e.position);
                            cx.notify();
                        }
                    }))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|this, _, _, _| {
                            if let Some(d) = &mut this.export_code {
                                d.selecting = false;
                            }
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, w, cx| this.close_export_code(w, cx)),
                    )
                    .child(card),
            )
            .with_priority(2),
        )
    }

    pub(super) fn open_export_code(
        &mut self,
        name: &'static str,
        code: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.export_code = Some(CodeDialog {
            name,
            code: code.into(),
            anchor: 0,
            head: 0,
            selecting: false,
        });
        window.focus(&self.code_focus);
        cx.notify();
    }

    pub(super) fn close_export_code(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.export_code = None;
        window.focus(&self.canvas_focus);
        cx.notify();
    }

    /// Copies the selection, or everything when `all` or nothing is selected.
    pub(super) fn copy_export_code(&mut self, all: bool, cx: &mut Context<Self>) {
        let Some(d) = &self.export_code else {
            return;
        };
        let selection = d.selection();
        let (text, what) = if all || selection.is_empty() {
            (&d.code[..], format!("{} code", d.name))
        } else {
            (&d.code[selection], "selection".to_string())
        };
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(text.to_string()));
        self.set_status(format!("Copied {what} to the clipboard"), false);
        cx.notify();
    }

    /// Popover under the New button listing the templates.
    pub(super) fn render_new_menu(
        &self,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let tt = *t;
        let mut menu = div()
            .id("new-menu")
            .flex()
            .flex_col()
            .w(px(260.))
            .p_1()
            .rounded(RADIUS)
            .bg(t.bg)
            .border_1()
            .border_color(t.border)
            .shadow_lg()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.new_menu = false;
                cx.notify();
            }))
            .child(label(t, "New project from template").px_2().py_1());
        for (k, template) in template::list(self.templates_dir.as_deref())
            .into_iter()
            .enumerate()
        {
            let detail = format!(
                "{} × {}",
                canvas::format_mm(template.doc.map.width),
                canvas::format_mm(template.doc.map.height)
            );
            let shapes = template.doc.map.obstacles.len() + template.doc.map.regions.len();
            menu = menu.child(
                div()
                    .id(("template", k))
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .h(px(30.))
                    .rounded(RADIUS)
                    .cursor_pointer()
                    .hover(move |s| s.bg(tt.elevated))
                    .child(icon(
                        if template.file.is_some() {
                            Icon::Map
                        } else {
                            Icon::FilePlus
                        },
                        14.,
                        t.muted,
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(13.))
                            .child(template.name.clone()),
                    )
                    .child(
                        div()
                            .font_family(FONT_MONO)
                            .text_size(px(10.))
                            .text_color(t.muted)
                            .child(if shapes > 0 {
                                format!("{shapes} shapes")
                            } else {
                                detail
                            }),
                    )
                    .on_click(cx.listener(move |this, _, w, cx| {
                        this.new_from_template(template.clone(), w, cx)
                    })),
            );
        }
        if self.templates_dir.is_some() {
            menu = menu.child(div().h(px(1.)).my_1().bg(t.border)).child(
                div()
                    .id("open-templates-folder")
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .h(px(30.))
                    .rounded(RADIUS)
                    .cursor_pointer()
                    .text_size(px(12.))
                    .text_color(t.muted)
                    .hover(move |s| s.bg(tt.elevated))
                    .child(icon(Icon::FolderOpen, 14., t.muted))
                    .child("Open templates folder")
                    .on_click(cx.listener(|this, _, _, cx| this.open_templates_folder(cx))),
            );
        }
        deferred(
            anchored()
                .offset(point(px(0.), px(32.)))
                .snap_to_window_with_margin(px(8.))
                .child(menu),
        )
        .with_priority(1)
    }

    pub(super) fn move_panel(
        &mut self,
        panel: PanelId,
        to: Side,
        before: Option<PanelId>,
        cx: &mut Context<Self>,
    ) {
        self.layout.move_panel(panel, to, before);
        self.layout.save();
        cx.notify();
    }

    /// A dock column, or a drop zone while a panel is dragged and the dock is empty.
    pub(super) fn render_dock(&self, side: Side, t: &Theme, cx: &mut Context<Self>) -> Option<Div> {
        let dock = self.layout.dock(side);
        let accent = t.accent;
        let on_drop =
            cx.listener(move |this, p: &DraggedPanel, _, cx| this.move_panel(p.0, side, None, cx));
        // A collapsed dock is only a drop zone while a panel is dragged.
        if dock.panels.is_empty() || dock.collapsed {
            return cx.has_active_drag().then(|| {
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .w(px(56.))
                    .h_full()
                    .border_1()
                    .border_color(t.border_strong)
                    .bg(t.bg)
                    .drag_over::<DraggedPanel>(move |s, _, _, _| s.bg(alpha(accent, 0.15)))
                    .on_drop(on_drop)
                    .child(icon(
                        if side == Side::Left {
                            Icon::PanelLeft
                        } else {
                            Icon::PanelRight
                        },
                        16.,
                        t.muted,
                    ))
            });
        }
        let mut col = div()
            .relative()
            .flex()
            .flex_col()
            .flex_none()
            .w(px(dock.width))
            .h_full()
            .bg(t.bg)
            .drag_over::<DraggedPanel>(move |s, _, _, _| s.bg(alpha(accent, 0.06)))
            .on_drop(on_drop);
        // Open panels share the height by their saved proportions; folded
        // ones are just a header.
        let open_total: f32 = dock
            .panels
            .iter()
            .zip(&dock.shares)
            .filter(|(p, _)| !self.layout.is_folded(**p))
            .map(|(_, s)| s)
            .sum();
        // Once the dock and the contents are measured, every open panel gets
        // its content height, with spare or missing height shared by `allocate`.
        let open: Vec<usize> = (0..dock.panels.len())
            .filter(|&k| !self.layout.is_folded(dock.panels[k]))
            .collect();
        let heights: Option<Vec<f32>> = {
            let m = self.metrics.borrow();
            let dock_h = m.dock[side as usize];
            let wanted: Option<Vec<(f32, f32)>> = open
                .iter()
                .map(|&k| {
                    let c = m.content.get(&dock.panels[k])?;
                    Some((HEADER_H + c + BODY_PAD_BOTTOM, dock.shares[k]))
                })
                .collect();
            let handles = (1..dock.panels.len())
                .filter(|&k| {
                    !self.layout.is_folded(dock.panels[k])
                        && !self.layout.is_folded(dock.panels[k - 1])
                })
                .count() as f32;
            let folded_h = (dock.panels.len() - open.len()) as f32 * HEADER_H;
            wanted
                .filter(|_| dock_h > 0.)
                .map(|w| allocate(dock_h - folded_h - handles, &w))
        };
        for (k, (&panel, &share)) in dock.panels.iter().zip(&dock.shares).enumerate() {
            let folded = self.layout.is_folded(panel);
            if k > 0 && !folded && !self.layout.is_folded(dock.panels[k - 1]) {
                col = col.child(self.split_handle(side, k - 1, t, cx));
            }
            let slot = Slot {
                share: (!folded).then(|| share / open_total.max(1e-6)),
                height: heights
                    .as_ref()
                    .and_then(|h| Some(h[open.iter().position(|&o| o == k)?])),
                // A folded panel is framed top and bottom; skip the top line when
                // the panel above is folded too, so the two don't make a double line.
                top_border: folded && (k == 0 || !self.layout.is_folded(dock.panels[k - 1])),
                // A folded panel at the very bottom of a full dock sits on the
                // status bar's own line, so it drops its bottom border.
                bottom_border: !(folded && k + 1 == dock.panels.len() && open_total > 0.),
            };
            col = col.child(self.render_panel(panel, side, slot, t, cx));
        }
        let view = cx.entity_id();
        let col = col.child(measure(&self.metrics, view, move |m, h| {
            let changed = (m.dock[side as usize] - h).abs() > 0.5;
            m.dock[side as usize] = h;
            changed
        }));
        Some(col)
    }

    /// A panel: header (fold chevron, drag grip, title, move button) and,
    /// unless folded (`share` is `None`), its body taking `share` of the dock.
    fn render_panel(
        &self,
        id: PanelId,
        side: Side,
        slot: Slot,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        let Slot {
            share,
            height,
            top_border,
            bottom_border,
        } = slot;
        let i = match id {
            PanelId::Selected => Icon::Pointer,
            PanelId::Outline => Icon::Layers,
            PanelId::Robot => Icon::Bot,
            PanelId::Environment => Icon::Map,
            PanelId::Project => Icon::Settings,
        };
        let folded = share.is_none();
        let accent = t.accent;
        let other = side.other();
        let header = div()
            .id(("panel-header", id as usize))
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .h(px(HEADER_H))
            .pl_2()
            .pr_1()
            .when(bottom_border, |d| d.border_b_1())
            .when(top_border, |d| d.border_t_1())
            .border_color(t.border)
            .cursor(CursorStyle::OpenHand)
            .on_drag(DraggedPanel(id), |p, _, _, cx| {
                cx.new(|_| DragPreview(p.0.title().into()))
            })
            .drag_over::<DraggedPanel>(move |s, _, _, _| s.bg(alpha(accent, 0.15)))
            .on_drop(cx.listener(move |this, p: &DraggedPanel, _, cx| {
                cx.stop_propagation();
                this.move_panel(p.0, side, Some(id), cx);
            }))
            .child(
                icon_button(
                    ("panel-fold", id as usize),
                    if folded {
                        Icon::ChevronRight
                    } else {
                        Icon::ChevronDown
                    },
                    if folded { "Expand" } else { "Collapse" },
                    false,
                    t,
                )
                .on_click(cx.listener(move |this, _, _, cx| this.toggle_panel_folded(id, cx))),
            )
            .child(icon(Icon::Grip, 14., t.muted))
            .child(icon(i, 14., t.muted))
            .child(
                div()
                    .flex_1()
                    .text_size(px(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(id.title()),
            )
            .child(
                icon_button(
                    ("panel-move", id as usize),
                    if other == Side::Left {
                        Icon::PanelLeft
                    } else {
                        Icon::PanelRight
                    },
                    if other == Side::Left {
                        "Move to the left dock"
                    } else {
                        "Move to the right dock"
                    },
                    false,
                    t,
                )
                .on_click(cx.listener(move |this, _, _, cx| this.move_panel(id, other, None, cx))),
            );
        let Some(share) = share else {
            return div().flex().flex_col().flex_none().child(header);
        };
        let body = match id {
            PanelId::Selected => self.render_selected(t, cx),
            PanelId::Outline => self.render_outline(t, cx),
            PanelId::Robot => self.render_robot(t, cx),
            PanelId::Environment => self.render_environment(t, cx),
            PanelId::Project => self.render_project(t, cx),
        };
        let view = cx.entity_id();
        let content =
            div()
                .relative()
                .child(body)
                .child(measure(&self.metrics, view, move |m, h| {
                    let old = m.content.insert(id, h);
                    old.is_none_or(|o| (o - h).abs() > 0.5)
                }));
        let mut panel = div().flex().flex_col().min_h_0();
        match height {
            Some(h) => panel = panel.flex_none().h(px(h)),
            // Not measured yet: content-sized, spare space by share.
            None => {
                panel = panel.flex_basis(auto()).flex_shrink();
                panel.style().flex_grow = Some(share);
            }
        }
        panel.child(header).child(
            div()
                .id(("panel-body", id as usize))
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .px_3()
                .pb_3()
                .child(content),
        )
    }

    pub(super) fn toggle_panel_folded(&mut self, panel: PanelId, cx: &mut Context<Self>) {
        self.layout.toggle_folded(panel);
        self.layout.save();
        cx.notify();
    }

    /// Drag handle between two stacked panels: a 1px divider whose grab area
    /// is a strip overlapping the bottom of the panel above (it can't extend
    /// downwards, the next panel's header is painted over it).
    fn split_handle(
        &self,
        side: Side,
        index: usize,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let accent = t.accent;
        div()
            .id(("split-line", side as usize * 16 + index))
            .relative()
            .flex_none()
            .h(px(1.))
            .w_full()
            .bg(t.border)
            .child(
                div()
                    .id(("split", side as usize * 16 + index))
                    .absolute()
                    .top(px(-4.))
                    .left_0()
                    .w_full()
                    .h(px(5.))
                    .cursor(CursorStyle::ResizeUpDown)
                    .hover(move |s| s.bg(alpha(accent, 0.4)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            let shares = &this.layout.dock(side).shares;
                            let start = (shares[index], shares[index + 1]);
                            this.drag = Drag::DockSplit {
                                side,
                                index,
                                start_y: canvas::to_vec(e.position).y,
                                start,
                            };
                        }),
                    ),
            )
    }

    /// Drag handle between a dock and the canvas.
    pub(super) fn width_handle(
        &self,
        side: Side,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        if !self.layout.is_open(side) {
            return None;
        }
        let accent = t.accent;
        Some(
            div()
                .id(("dock-width", side as usize))
                .flex_none()
                .flex()
                .justify_center()
                .w(px(5.))
                .h_full()
                .cursor(CursorStyle::ResizeLeftRight)
                .hover(move |s| s.bg(alpha(accent, 0.6)))
                .child(div().w(px(1.)).h_full().bg(t.border))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        let start = this.layout.dock(side).width;
                        this.drag = Drag::DockWidth {
                            side,
                            start_x: canvas::to_vec(e.position).x,
                            start,
                        };
                    }),
                ),
        )
    }

    /// One outline row: selectable, with a delete button revealed on hover.
    fn outline_row(&self, row: Row, t: &Theme, cx: &mut Context<Self>) -> Stateful<Div> {
        let Row {
            id,
            lead,
            name,
            detail,
            selects: selected,
            depth,
        } = row;
        let t = *t;
        let active = self.selection == selected;
        let trash_id = SharedString::from(format!("{id}-delete"));
        let eye_id = SharedString::from(format!("{id}-visibility"));
        let hidden = self.is_hidden(selected);
        // Waypoints follow their path's visibility; only top-level rows toggle it.
        let magnet = self.snaps_to(selected).map(|on| {
            snap_toggle(
                SharedString::from(format!("{id}-snap")),
                on,
                "outline-row",
                &t,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.toggle_snap(selected, cx);
            }))
        });
        let eye = (depth == 0).then(|| {
            eye_toggle(
                eye_id,
                hidden,
                "outline-row",
                if hidden { "Show" } else { "Hide" },
                &t,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.toggle_hidden(selected, cx);
            }))
        });
        div()
            .id(id)
            .group("outline-row")
            .flex()
            .items_center()
            .gap_2()
            .h(px(28.))
            .pl(px(8. + 16. * depth as f32))
            .pr_1()
            .rounded(RADIUS)
            .cursor_pointer()
            .when(active, |d| d.bg(alpha(t.accent, 0.15)))
            .when(!active, move |d| d.hover(move |s| s.bg(t.elevated)))
            .child(div().flex().when(hidden, |d| d.opacity(0.4)).child(lead))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(13.))
                    .truncate()
                    .when(hidden, |d| d.text_color(t.muted))
                    .child(name),
            )
            .child(
                div()
                    .font_family(FONT_MONO)
                    .text_size(px(10.))
                    .text_color(t.muted)
                    .child(detail),
            )
            // The row's icon buttons sit close together.
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(2.))
                    .children(magnet)
                    .children(eye)
                    .child(
                        div()
                            .id(trash_id)
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(22.))
                            .rounded(RADIUS)
                            .opacity(0.)
                            .group_hover("outline-row", |s| s.opacity(1.))
                            .hover(move |s| s.bg(alpha(t.danger, 0.15)))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.delete(selected, cx);
                            }))
                            .child(icon(Icon::Trash, 13., t.danger)),
                    ),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Selection::Path(p) | Selection::Waypoint { path: p, .. } = selected {
                    this.active_path = Some(p);
                }
                this.selection = selected;
                cx.notify();
            }))
    }

    fn group_header(
        &self,
        g: Group,
        title: &str,
        count: usize,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let collapsed = self.collapsed.contains(&g);
        let t = *t;
        let all_hidden = count > 0
            && match g {
                Group::Paths => self.doc.paths.iter().all(|p| p.hidden),
                Group::Obstacles => self.doc.map.obstacles.iter().all(|o| o.hidden),
                Group::Regions => self.doc.map.regions.iter().all(|r| r.hidden),
            };
        let tip = format!(
            "{} all {}",
            if all_hidden { "Show" } else { "Hide" },
            title.to_lowercase()
        );
        let eye = (count > 0).then(|| {
            eye_toggle(
                format!("group-{title}-visibility").into(),
                all_hidden,
                "outline-group",
                &tip,
                &t,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.toggle_group_hidden(g, cx);
            }))
        });
        div()
            .id(SharedString::from(format!("group-{title}")))
            .group("outline-group")
            .flex()
            .items_center()
            .gap_1()
            .h(px(28.))
            .mt_2()
            .cursor_pointer()
            .child(icon(
                if collapsed {
                    Icon::ChevronRight
                } else {
                    Icon::ChevronDown
                },
                14.,
                t.muted,
            ))
            .child(section_title(title, &t))
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(t.muted)
                    .child(count.to_string()),
            )
            .child(div().flex_1())
            .children(eye)
            .pr_1()
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.collapsed.remove(&g) {
                    this.collapsed.insert(g);
                }
                cx.notify();
            }))
    }

    pub(super) fn render_outline(&self, t: &Theme, cx: &mut Context<Self>) -> Div {
        let mut list = div().flex().flex_col();

        list = list.child(self.group_header(Group::Paths, "Paths", self.doc.paths.len(), t, cx));
        if !self.collapsed.contains(&Group::Paths) {
            if self.doc.paths.is_empty() {
                list = list.child(
                    label(t, "No paths yet — use New path in the toolbar")
                        .pl_2()
                        .py_1(),
                );
            }
            for (i, path) in self.doc.paths.iter().enumerate() {
                let expanded = self.expanded_paths.contains(&i);
                let chevron = div()
                    .id(("expand-path", i))
                    .flex()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        if !this.expanded_paths.remove(&i) {
                            this.expanded_paths.insert(i);
                        }
                        cx.notify();
                    }))
                    .child(icon(
                        if expanded {
                            Icon::ChevronDown
                        } else {
                            Icon::ChevronRight
                        },
                        14.,
                        t.muted,
                    ));
                let lead = div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(chevron)
                    .child(icon(Icon::Route, 14., t.fg));
                list = list.child(self.outline_row(
                    Row {
                        id: format!("path-{i}").into(),
                        lead,
                        name: path.name.clone(),
                        detail: format!("{:.2} m", path.length() / 1000.),
                        selects: Selection::Path(i),
                        depth: 0,
                    },
                    t,
                    cx,
                ));
                if expanded {
                    for index in 0..=path.segments.len() {
                        let lead = div()
                            .w(px(18.))
                            .font_family(FONT_MONO)
                            .text_size(px(10.))
                            .text_color(t.muted)
                            .child(index.to_string());
                        list = list.child(self.outline_row(
                            Row {
                                id: format!("waypoint-{i}-{index}").into(),
                                lead,
                                name: waypoint_label(path, index),
                                detail: String::new(),
                                selects: Selection::Waypoint { path: i, index },
                                depth: 1,
                            },
                            t,
                            cx,
                        ));
                    }
                }
            }
        }

        list = list.child(self.group_header(
            Group::Obstacles,
            "Obstacles",
            self.doc.map.obstacles.len(),
            t,
            cx,
        ));
        if !self.collapsed.contains(&Group::Obstacles) {
            for (i, o) in self.doc.map.obstacles.iter().enumerate() {
                let lead = div().flex().child(icon(shape_icon(&o.shape), 14., t.fg));
                list = list.child(self.outline_row(
                    Row {
                        id: format!("obstacle-{i}").into(),
                        lead,
                        name: o.name.clone(),
                        detail: String::new(),
                        selects: Selection::Obstacle(i),
                        depth: 0,
                    },
                    t,
                    cx,
                ));
            }
        }

        list = list.child(self.group_header(
            Group::Regions,
            "Regions",
            self.doc.map.regions.len(),
            t,
            cx,
        ));
        if !self.collapsed.contains(&Group::Regions) {
            for (i, r) in self.doc.map.regions.iter().enumerate() {
                let lead = div()
                    .size(px(10.))
                    .rounded_full()
                    .bg(canvas::region_color(t, r.color));
                list = list.child(self.outline_row(
                    Row {
                        id: format!("region-{i}").into(),
                        lead,
                        name: r.name.clone(),
                        detail: String::new(),
                        selects: Selection::Region(i),
                        depth: 0,
                    },
                    t,
                    cx,
                ));
            }
        }
        list
    }

    pub(super) fn render_selected(&self, t: &Theme, cx: &mut Context<Self>) -> Div {
        let body = match self.selection {
            Selection::None => None,
            Selection::Path(_) => self.render_path(t, cx),
            Selection::Waypoint { path, .. } => self.render_waypoint(t, cx).map(|d| {
                let name = self.doc.paths[path].name.clone();
                d.child(
                    button_icon(
                        "select-parent-path",
                        Some(Icon::Route),
                        &format!("Path: {name}"),
                        false,
                        t,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.selection = Selection::Path(path);
                        cx.notify();
                    })),
                )
            }),
            Selection::Obstacle(_) | Selection::Region(_) => self.render_shape(t, cx),
        };
        body.unwrap_or_else(|| {
            div()
                .flex()
                .flex_col()
                .gap_1()
                .py_3()
                .child(div().text_size(px(13.)).child("Nothing selected"))
                .child(label(
                    t,
                    "Click a path, waypoint or shape on the table or in the outline.",
                ))
        })
    }

    pub(super) fn render_robot(&self, t: &Theme, cx: &mut Context<Self>) -> Div {
        section(t)
            .child(self.fields(
                &[
                    Field::RobotLength,
                    Field::RobotWidth,
                    Field::RobotOffsetX,
                    Field::RobotOffsetY,
                    Field::RobotMargin,
                ],
                t,
                cx,
            ))
            .child(label(
                t,
                "The offset moves the body relative to the rotation centre (x forward, y left).",
            ))
    }

    pub(super) fn render_environment(&self, t: &Theme, cx: &mut Context<Self>) -> Div {
        let origin = self.doc.map.origin;
        let background = self
            .doc
            .map
            .background
            .as_ref()
            .and_then(|p| p.file_name())
            .map_or("None".to_string(), |n| n.to_string_lossy().into_owned());
        section(t)
            .child(self.fields(
                &[
                    Field::MapName,
                    Field::MapYear,
                    Field::MapWidth,
                    Field::MapHeight,
                ],
                t,
                cx,
            ))
            .child(label(t, "Origin"))
            .child(
                div()
                    .flex()
                    .gap_1()
                    .child(
                        chip("origin-bl", "Bottom-left", origin == Origin::BottomLeft, t).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.edit_doc(cx, |d| d.map.origin = Origin::BottomLeft)
                            }),
                        ),
                    )
                    .child(
                        chip("origin-tl", "Top-left", origin == Origin::TopLeft, t).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.edit_doc(cx, |d| d.map.origin = Origin::TopLeft)
                            }),
                        ),
                    ),
            )
            .child(Self::info(t, "Background", background))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .child(
                        button_icon("bg-set", None, "Set image", false, t)
                            .on_click(cx.listener(|this, _, w, cx| this.pick_background(w, cx))),
                    )
                    .child(
                        button_icon("bg-clear", None, "Clear", false, t).on_click(cx.listener(
                            |this, _, _, cx| this.edit_doc(cx, |d| d.map.background = None),
                        )),
                    ),
            )
            .child(section_title("Template", t))
            .child(label(
                t,
                "Save this table, its obstacles, regions and the robot to start new projects from.",
            ))
            .child(
                button_icon(
                    "save-template",
                    Some(Icon::Save),
                    "Save as template",
                    false,
                    t,
                )
                .on_click(cx.listener(|this, _, _, cx| this.save_template(cx))),
            )
    }

    pub(super) fn render_project(&self, t: &Theme, cx: &mut Context<Self>) -> Div {
        let exporter = EXPORTERS[self.export_format];
        let file = self
            .project_path
            .as_ref()
            .and_then(|p| p.file_name())
            .map_or("Not saved yet".to_string(), |n| {
                n.to_string_lossy().into_owned()
            });
        section(t)
            .child(Self::info(t, "File", file))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .child(
                        button_icon("project-open", Some(Icon::FolderOpen), "Open", false, t)
                            .on_click(
                                cx.listener(|this, _, w, cx| {
                                    this.open_project(&OpenProject, w, cx)
                                }),
                            ),
                    )
                    .child(
                        button_icon("project-save", Some(Icon::Save), "Save", false, t).on_click(
                            cx.listener(|this, _, w, cx| this.save_project(&SaveProject, w, cx)),
                        ),
                    )
                    .child(
                        button_icon("project-save-as", None, "Save as…", false, t).on_click(
                            cx.listener(|this, _, w, cx| {
                                this.save_project_as(&SaveProjectAs, w, cx)
                            }),
                        ),
                    ),
            )
            .child(section_title("Export", t))
            .child(
                div()
                    .flex()
                    .gap_1()
                    .children(EXPORTERS.iter().enumerate().map(|(i, e)| {
                        chip(("export-format", i), e.name(), i == self.export_format, t).on_click(
                            cx.listener(move |this, _, _, cx| {
                                this.export_format = i;
                                cx.notify();
                            }),
                        )
                    })),
            )
            .child(label(t, exporter.description()))
            .child(
                primary_button(
                    "project-export",
                    Some(Icon::Download),
                    &format!("Export {}", exporter.name()),
                    t,
                )
                .on_click(cx.listener(|this, _, w, cx| this.export(&Export, w, cx))),
            )
    }
}
