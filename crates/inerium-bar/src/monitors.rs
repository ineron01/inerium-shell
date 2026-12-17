use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use gdk4::prelude::*;
use gtk4::prelude::*;
use gtk4::{Application, ApplicationWindow, Box as GtkBox, CenterBox, GestureClick, Orientation, PickFlags, Widget};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use inerium_tools::bar::{BarConfig, BarPosition, ResolvedOutputBar};

/// Immutable description of a physical/logical monitor relevant to bar layout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MonitorSpec {
    pub connector: String,
    pub width: i32,
    pub height: i32,
    pub scale: i32,
}

/// Changes needed to reconcile the active bar windows with the current monitor list.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MonitorDiff {
    pub to_add: Vec<MonitorSpec>,
    pub to_remove: Vec<String>,
    pub to_recreate: Vec<MonitorSpec>,
}

/// Computes a deterministic diff between `current` tracked monitors and `incoming` monitors.
///
/// - Ignores empty/whitespace-only connectors.
/// - Ignores duplicate connectors in `incoming`, preserving the first valid entry.
/// - Marks disappeared connectors in `to_remove`, new ones in `to_add`, and geometry/scale
///   changes in `to_recreate`.
pub fn compute_monitor_diff(
    current: &HashMap<String, MonitorSpec>,
    incoming: &[MonitorSpec],
) -> MonitorDiff {
    let mut seen: HashSet<&str> = HashSet::new();
    let mut diff = MonitorDiff::default();

    for spec in incoming {
        let connector = spec.connector.as_str();
        if connector.trim().is_empty()
            || spec.width <= 0
            || spec.height <= 0
            || !seen.insert(connector)
        {
            continue;
        }

        match current.get(connector) {
            None => diff.to_add.push(spec.clone()),
            Some(existing) => {
                if existing.width != spec.width
                    || existing.height != spec.height
                    || existing.scale != spec.scale
                {
                    diff.to_recreate.push(spec.clone());
                }
            }
        }
    }

    for connector in current.keys() {
        if !seen.contains(connector.as_str()) {
            diff.to_remove.push(connector.clone());
        }
    }
    diff.to_remove.sort();

    diff
}

/// Context passed to modules when a bar window is created for a monitor.
#[derive(Clone)]
pub struct BarWindowContext {
    pub connector: String,
    pub monitor: gdk4::Monitor,
    pub window: ApplicationWindow,
    pub left_box: GtkBox,
    pub center_box: GtkBox,
    pub right_box: GtkBox,
    pub resolved: ResolvedOutputBar,
    pub config: BarConfig,
}

#[allow(dead_code)]
struct BarWindowSlot {
    spec: MonitorSpec,
    window: ApplicationWindow,
    root: CenterBox,
    left_box: GtkBox,
    center_box: GtkBox,
    right_box: GtkBox,
    resolved: Rc<RefCell<ResolvedOutputBar>>,
}

type WindowCreatedCallback = Rc<dyn Fn(&BarWindowContext)>;

#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct VisibilityState {
    hidden_outputs: HashSet<String>,
    global_hidden: bool,
}

impl VisibilityState {
    /// Applies a visibility change for `target` (`None` = global) across `known_outputs`,
    /// returning `(connector, visible)` pairs to apply to existing windows.
    fn set_visible<'a>(
        &mut self,
        target: Option<&str>,
        visible: bool,
        known_outputs: impl Iterator<Item = &'a str>,
    ) -> Vec<(String, bool)> {
        match target {
            Some(connector) => {
                if visible {
                    self.global_hidden = false;
                    self.hidden_outputs.remove(connector);
                } else {
                    self.hidden_outputs.insert(connector.to_string());
                }
                vec![(connector.to_string(), visible)]
            }
            None => {
                self.global_hidden = !visible;
                self.hidden_outputs.clear();
                let mut actions = Vec::new();
                for k in known_outputs {
                    if !visible {
                        self.hidden_outputs.insert(k.to_string());
                    }
                    actions.push((k.to_string(), visible));
                }
                actions
            }
        }
    }

    /// Computes whether `toggle_visible` should show (`true`) or hide (`false`) `target`.
    fn should_show_on_toggle<'a>(
        &self,
        target: Option<&str>,
        known_outputs: impl Iterator<Item = &'a str>,
    ) -> bool {
        match target {
            Some(connector) => self.hidden_outputs.contains(connector),
            None => {
                let mut outputs = known_outputs;
                !outputs.any(|k| !self.hidden_outputs.contains(k))
            }
        }
    }

    fn is_output_hidden(&self, connector: &str) -> bool {
        self.global_hidden || self.hidden_outputs.contains(connector)
    }
}

struct ManagerInner {
    app: Application,
    display: gdk4::Display,
    config: BarConfig,
    windows: HashMap<String, BarWindowSlot>,
    subscribed_monitors: Vec<glib::WeakRef<gdk4::Monitor>>,
    sync_source: Option<glib::SourceId>,
    visibility: VisibilityState,
    on_window_created: WindowCreatedCallback,
}

/// Manages per-monitor GTK4 Layer-Shell bar windows and hotplug/geometry updates.
pub struct MonitorManager {
    inner: Rc<RefCell<ManagerInner>>,
}

impl Drop for MonitorManager {
    fn drop(&mut self) {
        let (sync_source, windows) = {
            let mut st = self.inner.borrow_mut();
            let sync_source = st.sync_source.take();
            let windows: Vec<ApplicationWindow> =
                st.windows.drain().map(|(_, slot)| slot.window).collect();
            (sync_source, windows)
        };

        if let Some(source_id) = sync_source {
            source_id.remove();
        }
        for win in windows {
            win.close();
        }
    }
}

impl MonitorManager {
    /// Initializes the manager for the default GDK display, attaches monitor listeners,
    /// and creates initial bar windows.
    pub fn new(
        app: Application,
        config: BarConfig,
        on_window_created: impl Fn(&BarWindowContext) + 'static,
    ) -> Option<Self> {
        let display = gdk4::Display::default()?;
        let inner = Rc::new(RefCell::new(ManagerInner {
            app,
            display: display.clone(),
            config,
            windows: HashMap::new(),
            subscribed_monitors: Vec::new(),
            sync_source: None,
            visibility: VisibilityState::default(),
            on_window_created: Rc::new(on_window_created),
        }));

        let monitors = display.monitors();
        let weak_inner = Rc::downgrade(&inner);
        monitors.connect_items_changed(move |_, _, _, _| {
            if let Some(strong) = weak_inner.upgrade() {
                schedule_sync(&strong);
            }
        });

        sync_monitors(&inner);
        Some(Self { inner })
    }

    /// Replaces the active `BarConfig`. When only bar geometry (height, margins, spacing)
    /// changed, updates open windows in-place to avoid flicker; otherwise recreates windows.
    pub fn reload_config(&self, new_config: BarConfig) {
        let windows_to_close: Option<Vec<ApplicationWindow>> = {
            let mut st = self.inner.borrow_mut();
            if can_update_geometry_in_place(&st.config, &new_config) {
                st.config = new_config;
                for slot in st.windows.values() {
                    let resolved = st.config.resolve_for_output(&slot.spec.connector);
                    *slot.resolved.borrow_mut() = resolved.clone();
                    apply_bar_geometry(
                        &slot.window,
                        &slot.root,
                        &slot.left_box,
                        &slot.center_box,
                        &slot.right_box,
                        &resolved,
                    );
                }
                None
            } else {
                st.config = new_config;
                Some(st.windows.drain().map(|(_, slot)| slot.window).collect())
            }
        };

        if let Some(windows) = windows_to_close {
            for win in windows {
                win.close();
            }
            sync_monitors(&self.inner);
        }
    }

    /// Shows or hides the bar globally (`target = None`) or on a specific output connector.
    pub fn set_visible(&self, target: Option<&str>, visible: bool) {
        let mut actions: Vec<(ApplicationWindow, i32, bool)> = Vec::new();
        {
            let mut st = self.inner.borrow_mut();
            let known_outputs: Vec<String> = st.windows.keys().cloned().collect();
            let updates = st
                .visibility
                .set_visible(target, visible, known_outputs.iter().map(String::as_str));
            for (connector, vis) in updates {
                if let Some(slot) = st.windows.get(&connector) {
                    let ez = if vis {
                        let resolved = slot.resolved.borrow();
                        compute_exclusive_zone(resolved.height, resolved.window_gap)
                    } else {
                        0
                    };
                    actions.push((slot.window.clone(), ez, vis));
                }
            }
        }

        for (win, ez, vis) in actions {
            if vis {
                win.set_exclusive_zone(ez);
                win.set_visible(true);
                win.present();
            } else {
                win.set_exclusive_zone(0);
                win.set_visible(false);
            }
        }
    }

    /// Toggles bar visibility globally (`target = None`) or on a specific output connector.
    pub fn toggle_visible(&self, target: Option<&str>) {
        let should_show = {
            let st = self.inner.borrow();
            st.visibility
                .should_show_on_toggle(target, st.windows.keys().map(String::as_str))
        };
        self.set_visible(target, should_show);
    }
}

fn schedule_sync(inner: &Rc<RefCell<ManagerInner>>) {
    let mut st = inner.borrow_mut();
    if st.sync_source.is_some() {
        return;
    }

    let weak = Rc::downgrade(inner);
    let source_id = glib::idle_add_local_once(move || {
        if let Some(strong) = weak.upgrade() {
            {
                let mut st = strong.borrow_mut();
                st.sync_source = None;
            }
            sync_monitors(&strong);
        }
    });
    st.sync_source = Some(source_id);
}

fn spec_from_gdk_monitor(monitor: &gdk4::Monitor) -> Option<MonitorSpec> {
    let connector = monitor.connector()?.to_string();
    if connector.trim().is_empty() {
        return None;
    }
    let geom = monitor.geometry();
    if geom.width() <= 0 || geom.height() <= 0 {
        return None;
    }
    Some(MonitorSpec {
        connector,
        width: geom.width(),
        height: geom.height(),
        scale: monitor.scale_factor(),
    })
}

fn ensure_monitor_signals(inner: &Rc<RefCell<ManagerInner>>, st: &mut ManagerInner, mon: &gdk4::Monitor) {
    st.subscribed_monitors.retain(|w| w.upgrade().is_some());
    let already_subscribed = st
        .subscribed_monitors
        .iter()
        .any(|w| w.upgrade().as_ref() == Some(mon));
    if already_subscribed {
        return;
    }

    st.subscribed_monitors.push(mon.downgrade());

    let weak_connector = Rc::downgrade(inner);
    mon.connect_notify_local(Some("connector"), move |_, _| {
        if let Some(strong) = weak_connector.upgrade() {
            schedule_sync(&strong);
        }
    });

    let weak_geometry = Rc::downgrade(inner);
    mon.connect_notify_local(Some("geometry"), move |_, _| {
        if let Some(strong) = weak_geometry.upgrade() {
            schedule_sync(&strong);
        }
    });

    let weak_scale = Rc::downgrade(inner);
    mon.connect_notify_local(Some("scale-factor"), move |_, _| {
        if let Some(strong) = weak_scale.upgrade() {
            schedule_sync(&strong);
        }
    });
}

fn sync_monitors(inner: &Rc<RefCell<ManagerInner>>) {
    // Phase 1: snapshot monitors, compute diff, and extract windows to close while holding borrow.
    let (app, config, on_window_created, to_create, windows_to_close, gdk_monitors, visibility) = {
        let mut st = inner.borrow_mut();
        let model = st.display.monitors();
        let count = model.n_items();

        let mut incoming: Vec<MonitorSpec> = Vec::with_capacity(count as usize);
        let mut gdk_monitors: HashMap<String, gdk4::Monitor> = HashMap::new();

        for idx in 0..count {
            if let Some(obj) = model.item(idx)
                && let Ok(mon) = obj.downcast::<gdk4::Monitor>()
            {
                ensure_monitor_signals(inner, &mut st, &mon);
                if let Some(spec) = spec_from_gdk_monitor(&mon) {
                    if !st.config.resolve_for_output(&spec.connector).enabled {
                        continue;
                    }
                    gdk_monitors
                        .entry(spec.connector.clone())
                        .or_insert_with(|| mon.clone());
                    incoming.push(spec);
                }
            }
        }

        let current: HashMap<String, MonitorSpec> = st
            .windows
            .iter()
            .map(|(k, slot)| (k.clone(), slot.spec.clone()))
            .collect();

        let diff = compute_monitor_diff(&current, &incoming);
        let mut windows_to_close: Vec<ApplicationWindow> = Vec::new();

        for connector in &diff.to_remove {
            if let Some(slot) = st.windows.remove(connector) {
                windows_to_close.push(slot.window);
            }
        }
        for spec in &diff.to_recreate {
            if let Some(slot) = st.windows.remove(&spec.connector) {
                windows_to_close.push(slot.window);
            }
        }

        let mut to_create = diff.to_add;
        to_create.extend(diff.to_recreate);

        (
            st.app.clone(),
            st.config.clone(),
            Rc::clone(&st.on_window_created),
            to_create,
            windows_to_close,
            gdk_monitors,
            st.visibility.clone(),
        )
    };

    // Phase 2: close removed/recreated windows outside RefCell borrow to prevent reentrancy.
    for win in windows_to_close {
        win.close();
    }

    if to_create.is_empty() {
        return;
    }

    // Phase 3: construct and present new windows outside RefCell borrow.
    let mut created: Vec<(String, BarWindowSlot)> = Vec::with_capacity(to_create.len());
    for spec in to_create {
        if let Some(gdk_mon) = gdk_monitors.get(&spec.connector) {
            let start_hidden = visibility.is_output_hidden(&spec.connector);
            let slot = create_bar_window(
                &app,
                gdk_mon,
                spec.clone(),
                &config,
                start_hidden,
                &on_window_created,
            );
            created.push((spec.connector, slot));
        }
    }

    // Phase 4: store new windows and close any replaced windows outside RefCell borrow.
    if !created.is_empty() {
        let mut replaced_windows: Vec<ApplicationWindow> = Vec::new();
        {
            let mut st = inner.borrow_mut();
            for (connector, slot) in created {
                if let Some(replaced) = st.windows.insert(connector, slot) {
                    replaced_windows.push(replaced.window);
                }
            }
        }
        for win in replaced_windows {
            win.close();
        }
    }
}

/// Returns `true` when `new` differs from `old` only in bar geometry
/// (`height`, `margin_top`, `margin_bottom`, `window_gap`, `margin_x`, `spacing`),
/// so open windows can be updated in-place without closing and recreating them.
pub fn can_update_geometry_in_place(old: &BarConfig, new: &BarConfig) -> bool {
    old.bar.position == new.bar.position
        && old.bar.distro_icon == new.bar.distro_icon
        && old.left == new.left
        && old.center == new.center
        && old.right == new.right
        && old.groups == new.groups
        && old.modules == new.modules
        && old.custom == new.custom
        && old.outputs == new.outputs
}

/// Computes the layer-shell exclusive zone from bar `height` and signed `window_gap`.
///
/// Clamped to `>= 0` so negative offsets never emit `-1` (which disables exclusive-zone
/// avoidance across all layers in `wlr-layer-shell`).
pub fn compute_exclusive_zone(height: u32, window_gap: i32) -> i32 {
    (height as i32).saturating_add(window_gap).max(0)
}

fn apply_bar_geometry(
    window: &ApplicationWindow,
    root: &CenterBox,
    left_box: &GtkBox,
    center_box: &GtkBox,
    right_box: &GtkBox,
    resolved: &inerium_tools::bar::ResolvedOutputBar,
) {
    let thickness = resolved.height as i32;
    let exclusive_zone = compute_exclusive_zone(resolved.height, resolved.window_gap);

    match resolved.position {
        BarPosition::Top => {
            window.set_anchor(Edge::Left, true);
            window.set_anchor(Edge::Right, true);
            window.set_anchor(Edge::Top, true);
            window.set_anchor(Edge::Bottom, false);
            window.set_margin(Edge::Left, resolved.margin_x);
            window.set_margin(Edge::Right, resolved.margin_x);
            window.set_margin(Edge::Top, resolved.margin_top);
            window.set_margin(Edge::Bottom, 0);
        }
        BarPosition::Bottom => {
            window.set_anchor(Edge::Left, true);
            window.set_anchor(Edge::Right, true);
            window.set_anchor(Edge::Top, false);
            window.set_anchor(Edge::Bottom, true);
            window.set_margin(Edge::Left, resolved.margin_x);
            window.set_margin(Edge::Right, resolved.margin_x);
            window.set_margin(Edge::Top, 0);
            window.set_margin(Edge::Bottom, resolved.margin_bottom);
        }
        BarPosition::Left => {
            window.set_anchor(Edge::Top, true);
            window.set_anchor(Edge::Bottom, true);
            window.set_anchor(Edge::Left, true);
            window.set_anchor(Edge::Right, false);
            window.set_margin(Edge::Left, resolved.margin_x);
            window.set_margin(Edge::Right, 0);
            window.set_margin(Edge::Top, resolved.margin_top);
            window.set_margin(Edge::Bottom, resolved.margin_bottom);
        }
        BarPosition::Right => {
            window.set_anchor(Edge::Top, true);
            window.set_anchor(Edge::Bottom, true);
            window.set_anchor(Edge::Left, false);
            window.set_anchor(Edge::Right, true);
            window.set_margin(Edge::Left, 0);
            window.set_margin(Edge::Right, resolved.margin_x);
            window.set_margin(Edge::Top, resolved.margin_top);
            window.set_margin(Edge::Bottom, resolved.margin_bottom);
        }
    }
    window.set_exclusive_zone(exclusive_zone);

    if resolved.position.is_vertical() {
        window.set_default_size(thickness, -1);
        window.add_css_class("vertical");
        root.set_orientation(Orientation::Vertical);
        root.set_width_request(thickness);
        root.set_height_request(-1);
        root.set_hexpand(false);
        root.set_vexpand(true);
        left_box.set_orientation(Orientation::Vertical);
        center_box.set_orientation(Orientation::Vertical);
        right_box.set_orientation(Orientation::Vertical);
    } else {
        window.set_default_size(-1, thickness);
        window.remove_css_class("vertical");
        root.set_orientation(Orientation::Horizontal);
        root.set_height_request(thickness);
        root.set_width_request(-1);
        root.set_hexpand(true);
        root.set_vexpand(false);
        left_box.set_orientation(Orientation::Horizontal);
        center_box.set_orientation(Orientation::Horizontal);
        right_box.set_orientation(Orientation::Horizontal);
    }

    left_box.set_spacing(resolved.spacing);
    center_box.set_spacing(resolved.spacing);
    right_box.set_spacing(resolved.spacing);
    window.queue_resize();
}

fn create_bar_window(
    app: &Application,
    gdk_monitor: &gdk4::Monitor,
    spec: MonitorSpec,
    config: &BarConfig,
    start_hidden: bool,
    on_window_created: &WindowCreatedCallback,
) -> BarWindowSlot {
    let resolved = config.resolve_for_output(&spec.connector);

    let window = ApplicationWindow::builder()
        .application(app)
        .css_classes(["bar-window"])
        .build();

    window.init_layer_shell();
    window.set_namespace(Some("inerium-bar"));
    window.set_layer(Layer::Top);
    window.set_keyboard_mode(KeyboardMode::None);
    window.set_monitor(Some(gdk_monitor));

    let root = CenterBox::builder()
        .css_classes(["bar-root"])
        .hexpand(true)
        .build();

    let left_box = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .css_classes(["bar-left"])
        .build();
    let center_box = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .css_classes(["bar-center"])
        .build();
    let right_box = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .css_classes(["bar-right"])
        .build();

    apply_bar_geometry(
        &window,
        &root,
        &left_box,
        &center_box,
        &right_box,
        &resolved,
    );

    root.set_start_widget(Some(&left_box));
    root.set_center_widget(Some(&center_box));
    root.set_end_widget(Some(&right_box));

    let resolved_cell = Rc::new(RefCell::new(resolved.clone()));
    attach_background_click(
        &window,
        &root,
        &left_box,
        &center_box,
        &right_box,
        &spec.connector,
        &resolved_cell,
    );

    window.set_child(Some(&root));

    let ctx = BarWindowContext {
        connector: spec.connector.clone(),
        monitor: gdk_monitor.clone(),
        window: window.clone(),
        left_box: left_box.clone(),
        center_box: center_box.clone(),
        right_box: right_box.clone(),
        resolved,
        config: config.clone(),
    };
    on_window_created(&ctx);

    if start_hidden {
        window.set_exclusive_zone(0);
        window.set_visible(false);
    } else {
        window.present();
    }

    BarWindowSlot {
        spec,
        window,
        root,
        left_box,
        center_box,
        right_box,
        resolved: resolved_cell,
    }
}

fn is_empty_bar_target(
    picked: &Widget,
    root: &CenterBox,
    left_box: &GtkBox,
    center_box: &GtkBox,
    right_box: &GtkBox,
) -> bool {
    picked == root.upcast_ref::<Widget>()
        || picked == left_box.upcast_ref::<Widget>()
        || picked == center_box.upcast_ref::<Widget>()
        || picked == right_box.upcast_ref::<Widget>()
}

fn attach_background_click(
    window: &ApplicationWindow,
    root: &CenterBox,
    left_box: &GtkBox,
    center_box: &GtkBox,
    right_box: &GtkBox,
    connector: &str,
    resolved: &Rc<RefCell<ResolvedOutputBar>>,
) {
    let click = GestureClick::builder().button(gdk4::BUTTON_PRIMARY).build();
    let window_weak = window.downgrade();
    let root_weak = root.downgrade();
    let left_weak = left_box.downgrade();
    let center_weak = center_box.downgrade();
    let right_weak = right_box.downgrade();
    let connector = connector.to_string();
    let resolved_c = Rc::clone(resolved);

    click.connect_released(move |gesture, _, x, y| {
        let Some(root_w) = root_weak.upgrade() else {
            return;
        };
        let Some(picked) = root_w.pick(x, y, PickFlags::DEFAULT) else {
            return;
        };
        let (Some(left_w), Some(center_w), Some(right_w)) = (
            left_weak.upgrade(),
            center_weak.upgrade(),
            right_weak.upgrade(),
        ) else {
            return;
        };
        if !is_empty_bar_target(&picked, &root_w, &left_w, &center_w, &right_w) {
            return;
        }
        gesture.set_state(gtk4::EventSequenceState::Claimed);

        let resolved_now = resolved_c.borrow().clone();
        let anchor = window_weak
            .upgrade()
            .and_then(|win| crate::modules::click_popup_anchor(&win, &root_w, x, y, &resolved_now));
        crate::ipc::send_popup_command_anchored_async(
            "control",
            anchor,
            Some(&connector),
            resolved_now.position,
        );
    });

    root.add_controller(click);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn can_update_geometry_in_place_allows_geometry_only_changes() {
        let old = BarConfig::default();
        let mut new = old.clone();
        new.bar.height = 42;
        new.bar.margin_top = 12;
        new.bar.margin_bottom = 10;
        new.bar.window_gap = -8;
        new.bar.margin_x = 14;
        new.bar.spacing = 8;

        assert!(can_update_geometry_in_place(&old, &new));
    }

    #[test]
    fn compute_exclusive_zone_handles_signed_offsets_and_floor() {
        assert_eq!(compute_exclusive_zone(32, 0), 32);
        assert_eq!(compute_exclusive_zone(32, -10), 22);
        assert_eq!(compute_exclusive_zone(32, 8), 40);
        assert_eq!(compute_exclusive_zone(24, -32), 0);
    }

    #[test]
    fn can_update_geometry_in_place_rejects_position_or_module_changes() {
        let old = BarConfig::default();

        let mut pos_changed = old.clone();
        pos_changed.bar.position = BarPosition::Bottom;
        assert!(!can_update_geometry_in_place(&old, &pos_changed));

        let mut left_pos = old.clone();
        left_pos.bar.position = BarPosition::Left;
        assert!(!can_update_geometry_in_place(&old, &left_pos));

        let mut right_pos = old.clone();
        right_pos.bar.position = BarPosition::Right;
        assert!(!can_update_geometry_in_place(&left_pos, &right_pos));

        let mut left_geom = left_pos.clone();
        left_geom.bar.height = 48;
        left_geom.bar.margin_x = 10;
        assert!(can_update_geometry_in_place(&left_pos, &left_geom));

        let mut modules_changed = old.clone();
        modules_changed.left.push("spacer".to_string());
        assert!(!can_update_geometry_in_place(&old, &modules_changed));

        let mut distro_changed = old.clone();
        distro_changed.bar.distro_icon = "arch".to_string();
        assert!(!can_update_geometry_in_place(&old, &distro_changed));
    }

    fn spec(connector: &str, width: i32, height: i32, scale: i32) -> MonitorSpec {
        MonitorSpec {
            connector: connector.to_string(),
            width,
            height,
            scale,
        }
    }

    #[test]
    fn add_two_monitors() {
        let current = HashMap::new();
        let incoming = vec![
            spec("eDP-2", 2560, 1600, 1),
            spec("HDMI-A-1", 1920, 1080, 1),
        ];

        let diff = compute_monitor_diff(&current, &incoming);
        assert_eq!(diff.to_add, incoming);
        assert!(diff.to_remove.is_empty());
        assert!(diff.to_recreate.is_empty());
    }

    #[test]
    fn hotplug_remove_one() {
        let mut current = HashMap::new();
        current.insert("eDP-2".to_string(), spec("eDP-2", 2560, 1600, 1));
        current.insert("HDMI-A-1".to_string(), spec("HDMI-A-1", 1920, 1080, 1));

        let incoming = vec![spec("eDP-2", 2560, 1600, 1)];
        let diff = compute_monitor_diff(&current, &incoming);

        assert!(diff.to_add.is_empty());
        assert_eq!(diff.to_remove, vec!["HDMI-A-1".to_string()]);
        assert!(diff.to_recreate.is_empty());
    }

    #[test]
    fn geometry_or_scale_change_triggers_recreate() {
        let mut current = HashMap::new();
        current.insert("eDP-2".to_string(), spec("eDP-2", 2560, 1600, 1));
        current.insert("HDMI-A-1".to_string(), spec("HDMI-A-1", 1920, 1080, 1));

        let incoming = vec![
            spec("eDP-2", 2560, 1600, 2),
            spec("HDMI-A-1", 3840, 2160, 1),
        ];
        let diff = compute_monitor_diff(&current, &incoming);

        assert!(diff.to_add.is_empty());
        assert!(diff.to_remove.is_empty());
        assert_eq!(diff.to_recreate, incoming);
    }

    #[test]
    fn no_changes_produces_empty_diff() {
        let mut current = HashMap::new();
        current.insert("eDP-2".to_string(), spec("eDP-2", 2560, 1600, 1));

        let incoming = vec![spec("eDP-2", 2560, 1600, 1)];
        let diff = compute_monitor_diff(&current, &incoming);

        assert_eq!(diff, MonitorDiff::default());
    }

    #[test]
    fn ignores_empty_and_duplicate_connectors() {
        let current = HashMap::new();
        let incoming = vec![
            spec("", 1920, 1080, 1),
            spec("   ", 1920, 1080, 1),
            spec("eDP-2", 2560, 1600, 1),
            spec("eDP-2", 1920, 1080, 2),
        ];

        let diff = compute_monitor_diff(&current, &incoming);
        assert_eq!(diff.to_add, vec![spec("eDP-2", 2560, 1600, 1)]);
        assert!(diff.to_remove.is_empty());
        assert!(diff.to_recreate.is_empty());
    }

    #[test]
    fn full_disconnect_and_reconnect_dpms_scenario() {
        let mut current = HashMap::new();
        current.insert("eDP-2".to_string(), spec("eDP-2", 2560, 1600, 1));
        current.insert("HDMI-A-1".to_string(), spec("HDMI-A-1", 1920, 1080, 1));

        // DPMS / sleep: all monitors disconnected
        let disconnect_diff = compute_monitor_diff(&current, &[]);
        assert!(disconnect_diff.to_add.is_empty());
        assert_eq!(
            disconnect_diff.to_remove,
            vec!["HDMI-A-1".to_string(), "eDP-2".to_string()]
        );
        assert!(disconnect_diff.to_recreate.is_empty());

        // Apply disconnect
        for k in &disconnect_diff.to_remove {
            current.remove(k);
        }
        assert!(current.is_empty());

        // Wakeup: monitors reconnect
        let reconnect_incoming = vec![
            spec("eDP-2", 2560, 1600, 1),
            spec("HDMI-A-1", 1920, 1080, 1),
        ];
        let reconnect_diff = compute_monitor_diff(&current, &reconnect_incoming);
        assert_eq!(reconnect_diff.to_add, reconnect_incoming);
        assert!(reconnect_diff.to_remove.is_empty());
        assert!(reconnect_diff.to_recreate.is_empty());
    }

    #[test]
    fn ignores_zero_or_negative_geometry() {
        let current = HashMap::new();
        let incoming = vec![
            spec("eDP-2", 0, 0, 1),
            spec("DP-1", -1920, 1080, 1),
            spec("HDMI-A-1", 1920, 0, 1),
            spec("DP-2", 2560, 1600, 1),
        ];

        let diff = compute_monitor_diff(&current, &incoming);
        assert_eq!(diff.to_add, vec![spec("DP-2", 2560, 1600, 1)]);
        assert!(diff.to_remove.is_empty());
        assert!(diff.to_recreate.is_empty());
    }

    #[test]
    fn visibility_hide_then_toggle_output_twice_shows_then_hides() {
        let mut vis = VisibilityState::default();
        let outputs = ["eDP-2", "HDMI-A-1"];

        // Global hide: both outputs become hidden and global_hidden is set.
        vis.set_visible(None, false, outputs.iter().copied());
        assert!(vis.is_output_hidden("eDP-2"));
        assert!(vis.is_output_hidden("HDMI-A-1"));

        // First toggle on eDP-2: should show eDP-2 and clear global_hidden,
        // leaving HDMI-A-1 hidden.
        let show_edp = vis.should_show_on_toggle(Some("eDP-2"), outputs.iter().copied());
        assert!(show_edp);
        vis.set_visible(Some("eDP-2"), show_edp, outputs.iter().copied());
        assert!(!vis.is_output_hidden("eDP-2"));
        assert!(vis.is_output_hidden("HDMI-A-1"));

        // Global toggle while eDP-2 is visible should hide all outputs.
        assert!(!vis.should_show_on_toggle(None, outputs.iter().copied()));

        // Second toggle on eDP-2: should hide eDP-2 again.
        let show_edp_again = vis.should_show_on_toggle(Some("eDP-2"), outputs.iter().copied());
        assert!(!show_edp_again);
        vis.set_visible(Some("eDP-2"), show_edp_again, outputs.iter().copied());
        assert!(vis.is_output_hidden("eDP-2"));
        assert!(vis.is_output_hidden("HDMI-A-1"));

        // Global toggle while all outputs are hidden should show all outputs.
        assert!(vis.should_show_on_toggle(None, outputs.iter().copied()));
    }
}
