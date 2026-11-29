//! Dock layout: which panels sit in the left and right docks, in what order,
//! and how big they are. Persisted to the user's config directory.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

pub const MIN_WIDTH: f32 = 200.;
pub const MAX_WIDTH: f32 = 640.;
/// Smallest share of a dock's height a panel can be resized to.
const MIN_SHARE: f32 = 0.12;

/// Splits `avail` px of dock height between expanded panels. Each is
/// `(wanted, weight)`: the height that shows its whole content, and its share
/// of whatever is spare or short. A panel that needs less than its fair share
/// keeps its whole content and the rest divide what remains, so panels that
/// fit never scroll and the ones that don't scroll as little as possible.
pub fn allocate(avail: f32, panels: &[(f32, f32)]) -> Vec<f32> {
    let weight = |i: usize| panels[i].1.max(1e-6);
    let wanted: f32 = panels.iter().map(|p| p.0).sum();
    if wanted <= avail {
        let total: f32 = (0..panels.len()).map(weight).sum();
        return (0..panels.len())
            .map(|i| panels[i].0 + (avail - wanted) * weight(i) / total)
            .collect();
    }
    let mut out = vec![0.; panels.len()];
    let mut active: Vec<usize> = (0..panels.len()).collect();
    let mut left = avail;
    loop {
        let total: f32 = active.iter().map(|&i| weight(i)).sum();
        let fits: Vec<usize> = active
            .iter()
            .copied()
            .filter(|&i| panels[i].0 <= left * weight(i) / total)
            .collect();
        if fits.is_empty() {
            for &i in &active {
                out[i] = left * weight(i) / total;
            }
            return out;
        }
        for i in fits {
            out[i] = panels[i].0;
            left -= panels[i].0;
            active.retain(|&a| a != i);
        }
        if active.is_empty() {
            return out;
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PanelId {
    Selected,
    Outline,
    Robot,
    /// Layouts from before the settings tabs became panels have "Settings";
    /// older ones still have "Map".
    #[serde(alias = "Settings", alias = "Map")]
    Environment,
    Project,
}

impl PanelId {
    pub const ALL: [PanelId; 5] = [
        PanelId::Selected,
        PanelId::Outline,
        PanelId::Robot,
        PanelId::Environment,
        PanelId::Project,
    ];

    pub fn title(self) -> &'static str {
        match self {
            PanelId::Selected => "Selected",
            PanelId::Outline => "Outline",
            PanelId::Robot => "Robot",
            PanelId::Environment => "Environment",
            PanelId::Project => "Project",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Side {
    Left,
    Right,
}

impl Side {
    pub fn other(self) -> Side {
        match self {
            Side::Left => Side::Right,
            Side::Right => Side::Left,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Dock {
    pub panels: Vec<PanelId>,
    /// Share of the dock's height per panel; sums to 1.
    pub shares: Vec<f32>,
    pub width: f32,
    /// Folded away to give the canvas room; the panels stay assigned.
    #[serde(default)]
    pub collapsed: bool,
}

impl Dock {
    fn normalize(&mut self) {
        self.shares.resize(self.panels.len(), 1.);
        let sum: f32 = self.shares.iter().sum();
        if sum > 0. {
            self.shares.iter_mut().for_each(|s| *s /= sum);
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Layout {
    pub left: Dock,
    pub right: Dock,
    /// Panels folded down to their header.
    #[serde(default)]
    pub folded: Vec<PanelId>,
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            left: Dock {
                panels: vec![PanelId::Outline, PanelId::Selected],
                shares: vec![0.55, 0.45],
                width: 280.,
                collapsed: false,
            },
            right: Dock {
                panels: vec![PanelId::Robot, PanelId::Environment, PanelId::Project],
                shares: vec![0.25, 0.5, 0.25],
                width: 300.,
                collapsed: false,
            },
            folded: Vec::new(),
        }
    }
}

impl Layout {
    pub fn dock(&self, side: Side) -> &Dock {
        match side {
            Side::Left => &self.left,
            Side::Right => &self.right,
        }
    }

    pub fn dock_mut(&mut self, side: Side) -> &mut Dock {
        match side {
            Side::Left => &mut self.left,
            Side::Right => &mut self.right,
        }
    }

    /// True if the dock is shown: it has panels and isn't collapsed.
    pub fn is_open(&self, side: Side) -> bool {
        let dock = self.dock(side);
        !dock.collapsed && !dock.panels.is_empty()
    }

    pub fn is_folded(&self, panel: PanelId) -> bool {
        self.folded.contains(&panel)
    }

    /// Folds a panel down to its header, or unfolds it.
    pub fn toggle_folded(&mut self, panel: PanelId) {
        if let Some(i) = self.folded.iter().position(|&p| p == panel) {
            self.folded.remove(i);
        } else {
            self.folded.push(panel);
        }
    }

    pub fn toggle_collapsed(&mut self, side: Side) {
        let dock = self.dock_mut(side);
        dock.collapsed = !dock.collapsed;
    }

    #[cfg(test)]
    pub fn side_of(&self, panel: PanelId) -> Side {
        if self.left.panels.contains(&panel) {
            Side::Left
        } else {
            Side::Right
        }
    }

    /// Moves `panel` into the dock on `to`, before `before` (or at the end).
    pub fn move_panel(&mut self, panel: PanelId, to: Side, before: Option<PanelId>) {
        if before == Some(panel) {
            return;
        }
        for side in [Side::Left, Side::Right] {
            let dock = self.dock_mut(side);
            if let Some(i) = dock.panels.iter().position(|&p| p == panel) {
                dock.panels.remove(i);
                dock.shares.remove(i);
                dock.normalize();
            }
        }
        let dock = self.dock_mut(to);
        // Dropping a panel on a collapsed dock opens it.
        dock.collapsed = false;
        let i = before
            .and_then(|b| dock.panels.iter().position(|&p| p == b))
            .unwrap_or(dock.panels.len());
        // The newcomer gets an equal share.
        let share = 1. / (dock.panels.len() + 1) as f32;
        dock.shares.iter_mut().for_each(|s| *s *= 1. - share);
        dock.panels.insert(i, panel);
        dock.shares.insert(i, share);
        dock.normalize();
    }

    pub fn set_width(&mut self, side: Side, width: f32) {
        self.dock_mut(side).width = width.clamp(MIN_WIDTH, MAX_WIDTH);
    }

    /// Moves the boundary below panel `i` by `delta` (a share of the dock height).
    pub fn resize_split(&mut self, side: Side, i: usize, start: (f32, f32), delta: f32) {
        let dock = self.dock_mut(side);
        if i + 1 >= dock.shares.len() {
            return;
        }
        let total = start.0 + start.1;
        let a =
            (start.0 + delta).clamp(MIN_SHARE.min(total / 2.), total - MIN_SHARE.min(total / 2.));
        dock.shares[i] = a;
        dock.shares[i + 1] = total - a;
    }

    /// Repairs layouts from older versions or hand edits: every panel exactly once.
    fn sanitize(mut self) -> Self {
        let mut seen = Vec::new();
        for side in [Side::Left, Side::Right] {
            let dock = self.dock_mut(side);
            let mut panels = Vec::new();
            let mut shares = Vec::new();
            for (i, p) in dock.panels.iter().enumerate() {
                if !seen.contains(p) {
                    seen.push(*p);
                    panels.push(*p);
                    shares.push(dock.shares.get(i).copied().unwrap_or(1.).max(MIN_SHARE));
                }
            }
            dock.panels = panels;
            dock.shares = shares;
            dock.width = dock.width.clamp(MIN_WIDTH, MAX_WIDTH);
            dock.normalize();
        }
        for p in PanelId::ALL {
            if !seen.contains(&p) {
                self.move_panel(p, Side::Right, None);
            }
        }
        self.folded.sort_by_key(|p| *p as usize);
        self.folded.dedup();
        self
    }

    fn file() -> Option<PathBuf> {
        Some(crate::model::config_dir()?.join("layout.json"))
    }

    /// The saved layout, or the default. Tests always get the default.
    pub fn load() -> Self {
        if cfg!(test) {
            return Self::default();
        }
        Self::file()
            .and_then(|f| std::fs::read_to_string(f).ok())
            .and_then(|s| serde_json::from_str::<Layout>(&s).ok())
            .map(Layout::sanitize)
            .unwrap_or_default()
    }

    /// Best effort: a layout that can't be saved isn't worth an error.
    pub fn save(&self) {
        if cfg!(test) {
            return;
        }
        if let Some(file) = Self::file()
            && let Some(dir) = file.parent()
            && std::fs::create_dir_all(dir).is_ok()
            && let Ok(json) = serde_json::to_string_pretty(self)
        {
            let _ = std::fs::write(file, json);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sum(d: &Dock) -> f32 {
        d.shares.iter().sum()
    }

    #[test]
    fn move_between_docks_keeps_shares_normalized() {
        let mut l = Layout::default();
        l.move_panel(PanelId::Outline, Side::Right, Some(PanelId::Environment));
        assert_eq!(l.left.panels, [PanelId::Selected]);
        assert_eq!(
            l.right.panels,
            [
                PanelId::Robot,
                PanelId::Outline,
                PanelId::Environment,
                PanelId::Project
            ]
        );
        assert!((sum(&l.left) - 1.).abs() < 1e-6 && (sum(&l.right) - 1.).abs() < 1e-6);
        assert_eq!(l.side_of(PanelId::Outline), Side::Right);

        l.move_panel(PanelId::Selected, Side::Right, None);
        assert!(l.left.panels.is_empty());
        assert_eq!(l.right.panels.len(), 5);
    }

    #[test]
    fn reorder_within_a_dock() {
        let mut l = Layout::default();
        l.move_panel(PanelId::Selected, Side::Left, Some(PanelId::Outline));
        assert_eq!(l.left.panels, [PanelId::Selected, PanelId::Outline]);
    }

    #[test]
    fn collapsing_keeps_panels_and_a_drop_reopens() {
        let mut l = Layout::default();
        l.toggle_collapsed(Side::Right);
        assert!(!l.is_open(Side::Right));
        assert_eq!(
            l.right.panels,
            [PanelId::Robot, PanelId::Environment, PanelId::Project]
        );
        l.move_panel(PanelId::Outline, Side::Right, None);
        assert!(l.is_open(Side::Right));
        // Older layout files have no `collapsed` field.
        let old = r#"{"panels":["Settings"],"shares":[1.0],"width":300.0}"#;
        assert!(!serde_json::from_str::<Dock>(old).unwrap().collapsed);
    }

    #[test]
    fn resize_is_clamped() {
        let mut l = Layout::default();
        l.set_width(Side::Left, 10.);
        assert_eq!(l.left.width, MIN_WIDTH);
        l.resize_split(Side::Left, 0, (0.45, 0.55), 0.9);
        assert!((l.left.shares[1] - MIN_SHARE).abs() < 1e-6);
        assert!((sum(&l.left) - 1.).abs() < 1e-6);
    }

    #[test]
    fn sanitize_restores_missing_and_duplicate_panels() {
        let broken = Layout {
            left: Dock {
                panels: vec![PanelId::Outline, PanelId::Outline],
                shares: vec![1.],
                width: 9999.,
                collapsed: false,
            },
            right: Dock {
                panels: vec![],
                shares: vec![],
                width: 300.,
                collapsed: false,
            },
            folded: vec![PanelId::Environment, PanelId::Environment],
        }
        .sanitize();
        assert_eq!(broken.left.panels, [PanelId::Outline]);
        assert_eq!(broken.left.width, MAX_WIDTH);
        let mut all: Vec<_> = broken
            .left
            .panels
            .iter()
            .chain(&broken.right.panels)
            .collect();
        all.sort_by_key(|p| p.title());
        assert_eq!(all.len(), 5);
        assert_eq!(broken.folded, [PanelId::Environment]);
    }

    #[test]
    fn folding_toggles() {
        let mut l = Layout::default();
        l.toggle_folded(PanelId::Robot);
        assert!(l.is_folded(PanelId::Robot) && !l.is_folded(PanelId::Environment));
        l.toggle_folded(PanelId::Robot);
        assert!(!l.is_folded(PanelId::Robot));
    }

    #[test]
    fn old_settings_panel_becomes_environment_and_the_rest_are_added() {
        let old = r#"{
            "left": {"panels":["Selected","Outline"],"shares":[0.5,0.5],"width":280.0},
            "right": {"panels":["Settings"],"shares":[1.0],"width":300.0}
        }"#;
        let l = serde_json::from_str::<Layout>(old).unwrap().sanitize();
        assert_eq!(
            l.right.panels,
            [PanelId::Environment, PanelId::Robot, PanelId::Project]
        );
        assert!(l.folded.is_empty());
    }

    #[test]
    fn the_map_panel_was_renamed_environment() {
        let old = r#"{
            "left": {"panels":["Selected","Outline"],"shares":[0.5,0.5],"width":280.0},
            "right": {"panels":["Robot","Map","Project"],"shares":[0.3,0.4,0.3],"width":300.0},
            "folded": ["Map"]
        }"#;
        let l = serde_json::from_str::<Layout>(old).unwrap().sanitize();
        assert_eq!(
            l.right.panels,
            [PanelId::Robot, PanelId::Environment, PanelId::Project]
        );
        assert_eq!(l.folded, [PanelId::Environment]);
    }

    #[test]
    fn spare_height_goes_by_weight() {
        let h = allocate(500., &[(100., 1.), (200., 3.)]);
        assert!(
            (h[0] - 150.).abs() < 1e-3 && (h[1] - 350.).abs() < 1e-3,
            "{h:?}"
        );
    }

    #[test]
    fn a_small_panel_keeps_its_whole_content_when_short() {
        // The small one needs 100 (under its half of 600): it isn't squeezed.
        let h = allocate(600., &[(100., 1.), (2000., 1.)]);
        assert!(
            (h[0] - 100.).abs() < 1e-3 && (h[1] - 500.).abs() < 1e-3,
            "{h:?}"
        );
    }

    #[test]
    fn two_large_panels_split_by_weight() {
        let h = allocate(600., &[(2000., 1.), (2000., 2.)]);
        assert!(
            (h[0] - 200.).abs() < 1e-3 && (h[1] - 400.).abs() < 1e-3,
            "{h:?}"
        );
        assert!((allocate(100., &[(50., 1.)])[0] - 100.).abs() < 1e-3);
    }
}
