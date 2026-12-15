pub mod audio;
pub mod battery;
pub mod bluetooth;
pub mod custom;
pub mod hotspot;
pub mod hwmon;
pub mod layout;
pub mod mpris;
pub mod network;
pub mod notifications;

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::mpsc;
use std::thread::JoinHandle;

use gtk4::prelude::*;
use gtk4::{Application, ApplicationWindow, Box as GtkBox, Button, GestureClick, Orientation, Widget};
use inerium_i18n::Lang;
use inerium_tools::bar::{BarGroupConfig, BarPosition, BuiltinModuleConfig};

use crate::clock::ClockController;
use crate::ipc;
use crate::monitors::BarWindowContext;
use crate::tray::TrayController;
use crate::workspaces::WorkspacesController;

const DND_POLL_INTERVAL_SECS: u32 = 15;
const DND_ICON_ON: &str = "󰂛";
const DND_ICON_OFF: &str = "󰂚";
const CONTROL_ICON: &str = "";
const POWER_ICON: &str = "⏻";

/// Resolved entry inside a bar zone (`left`, `center`, or `right`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ZoneEntry {
    Module(String),
    Group { name: String, modules: Vec<String> },
}

/// Expands `group/<name>` tokens against `groups`, dropping nested `group/...` tokens
/// to prevent cycles and skipping missing or empty groups.
pub fn resolve_zone_entries(
    tokens: &[String],
    groups: &BTreeMap<String, BarGroupConfig>,
) -> Vec<ZoneEntry> {
    let mut result = Vec::with_capacity(tokens.len());

    for raw in tokens {
        let token = raw.trim();
        if token.is_empty() {
            continue;
        }

        if let Some(group_name) = token.strip_prefix("group/") {
            let group_name = group_name.trim();
            if group_name.is_empty() {
                continue;
            }
            let Some(group_cfg) = groups.get(group_name) else {
                continue;
            };
            let modules: Vec<String> = group_cfg
                .modules
                .iter()
                .map(|m| m.trim())
                .filter(|m| !m.is_empty() && !m.starts_with("group/"))
                .map(str::to_string)
                .collect();
            if modules.is_empty() {
                continue;
            }
            result.push(ZoneEntry::Group {
                name: group_name.to_string(),
                modules,
            });
        } else {
            result.push(ZoneEntry::Module(token.to_string()));
        }
    }

    result
}

/// Computes the monitor-local X coordinate for a point inside a widget.
pub fn compute_monitor_x(margin_x: i32, widget_x: f32, offset_in_widget: f32) -> i32 {
    (margin_x as f32 + widget_x + offset_in_widget).round() as i32
}

/// Computes the monitor-local Y coordinate for a point inside a widget.
pub fn compute_monitor_y(margin_top: i32, widget_y: f32, offset_in_widget: f32) -> i32 {
    (margin_top as f32 + widget_y + offset_in_widget).round() as i32
}

/// Computes the popup anchor coordinate (`--x` or `--y`) at the center of `widget`.
pub fn widget_popup_anchor(
    window: &ApplicationWindow,
    widget: &impl IsA<Widget>,
    resolved: &inerium_tools::bar::ResolvedOutputBar,
) -> Option<ipc::PopupCoord> {
    let bounds = widget.compute_bounds(window)?;
    if resolved.position.is_vertical() {
        Some(ipc::PopupCoord::Y(compute_monitor_y(
            resolved.margin_top,
            bounds.y(),
            bounds.height() * 0.5,
        )))
    } else {
        Some(ipc::PopupCoord::X(compute_monitor_x(
            resolved.margin_x,
            bounds.x(),
            bounds.width() * 0.5,
        )))
    }
}

/// Computes the popup anchor coordinate (`--x` or `--y`) for a pointer click inside `widget`.
pub fn click_popup_anchor(
    window: &ApplicationWindow,
    widget: &impl IsA<Widget>,
    local_x: f64,
    local_y: f64,
    resolved: &inerium_tools::bar::ResolvedOutputBar,
) -> Option<ipc::PopupCoord> {
    let bounds = widget.compute_bounds(window)?;
    if resolved.position.is_vertical() {
        Some(ipc::PopupCoord::Y(compute_monitor_y(
            resolved.margin_top,
            bounds.y(),
            local_y as f32,
        )))
    } else {
        Some(ipc::PopupCoord::X(compute_monitor_x(
            resolved.margin_x,
            bounds.x(),
            local_x as f32,
        )))
    }
}

#[derive(Debug, Clone, Copy)]
enum DndWorkerMsg {
    Refresh,
    Toggle,
}

struct DndInner {
    active: bool,
    buttons: Vec<glib::WeakRef<Button>>,
    worker_tx: Option<mpsc::Sender<DndWorkerMsg>>,
    worker_handle: Option<JoinHandle<()>>,
    poll_source: Option<glib::SourceId>,
}

/// Shared Do-Not-Disturb controller across all monitor bar windows.
pub struct DndController {
    inner: Rc<RefCell<DndInner>>,
}

impl Drop for DndController {
    fn drop(&mut self) {
        let (poll_source, worker_handle) = {
            let mut st = self.inner.borrow_mut();
            st.worker_tx = None;
            st.buttons.clear();
            (st.poll_source.take(), st.worker_handle.take())
        };

        if let Some(source_id) = poll_source {
            source_id.remove();
        }
        if let Some(handle) = worker_handle {
            let _ = handle.join();
        }
    }
}

impl DndController {
    /// Creates the shared DND controller, spawns its single worker thread, and starts
    /// the 15-second fallback sync timer.
    pub fn new() -> Rc<Self> {
        let (worker_tx, worker_rx) = mpsc::channel::<DndWorkerMsg>();
        let (ui_tx, ui_rx) = async_channel::unbounded::<bool>();

        let worker_handle = std::thread::spawn(move || {
            let initial = inerium_tools::tools::dnd::is_dnd_active();
            let _ = ui_tx.send_blocking(initial);

            while let Ok(msg) = worker_rx.recv() {
                match msg {
                    DndWorkerMsg::Refresh => {
                        let active = inerium_tools::tools::dnd::is_dnd_active();
                        let _ = ui_tx.send_blocking(active);
                    }
                    DndWorkerMsg::Toggle => {
                        inerium_tools::tools::dnd::toggle_dnd();
                        let active = inerium_tools::tools::dnd::is_dnd_active();
                        let _ = ui_tx.send_blocking(active);
                    }
                }
            }
        });

        let inner = Rc::new(RefCell::new(DndInner {
            active: false,
            buttons: Vec::new(),
            worker_tx: Some(worker_tx),
            worker_handle: Some(worker_handle),
            poll_source: None,
        }));

        let weak_for_rx = Rc::downgrade(&inner);
        glib::spawn_future_local(async move {
            while let Ok(active) = ui_rx.recv().await {
                if let Some(strong) = weak_for_rx.upgrade() {
                    apply_dnd_state(&strong, active);
                } else {
                    break;
                }
            }
        });

        let weak_for_timer = Rc::downgrade(&inner);
        let source_id = glib::timeout_add_seconds_local(DND_POLL_INTERVAL_SECS, move || {
            let Some(strong) = weak_for_timer.upgrade() else {
                return glib::ControlFlow::Break;
            };
            let tx = strong.borrow().worker_tx.clone();
            if let Some(tx) = tx {
                let _ = tx.send(DndWorkerMsg::Refresh);
            }
            glib::ControlFlow::Continue
        });
        inner.borrow_mut().poll_source = Some(source_id);

        Rc::new(Self { inner })
    }

    /// Triggers an asynchronous DND state refresh from the worker thread.
    pub fn trigger_refresh(&self) {
        let tx = self.inner.borrow().worker_tx.clone();
        if let Some(tx) = tx {
            let _ = tx.send(DndWorkerMsg::Refresh);
        }
    }

    /// Toggles DND state asynchronously in the worker thread.
    pub fn trigger_toggle(&self) {
        let tx = self.inner.borrow().worker_tx.clone();
        if let Some(tx) = tx {
            let _ = tx.send(DndWorkerMsg::Toggle);
        }
    }

    /// Updates localized tooltips on all live DND buttons.
    pub fn refresh_locale(&self) {
        let (active, buttons) = {
            let mut st = self.inner.borrow_mut();
            st.buttons.retain(|w| w.upgrade().is_some());
            let buttons: Vec<Button> = st.buttons.iter().filter_map(|w| w.upgrade()).collect();
            (st.active, buttons)
        };
        let tooltip = dnd_tooltip(active, Lang::get());
        for btn in buttons {
            btn.set_tooltip_text(Some(tooltip));
        }
    }

    fn register_button(&self, btn: &Button) {
        let active = {
            let mut st = self.inner.borrow_mut();
            st.buttons.retain(|w| w.upgrade().is_some());
            st.buttons.push(btn.downgrade());
            st.active
        };
        update_dnd_button(btn, active, Lang::get());
    }
}

fn apply_dnd_state(inner: &Rc<RefCell<DndInner>>, active: bool) {
    let buttons: Vec<Button> = {
        let mut st = inner.borrow_mut();
        st.active = active;
        st.buttons.retain(|w| w.upgrade().is_some());
        st.buttons.iter().filter_map(|w| w.upgrade()).collect()
    };

    let lang = Lang::get();
    for btn in buttons {
        update_dnd_button(&btn, active, lang);
    }
}

fn dnd_tooltip(active: bool, lang: Lang) -> &'static str {
    match (active, lang) {
        (true, Lang::En) => {
            "Notifications: Disabled (Do Not Disturb)\nLMB: Toggle DND · RMB: Notification Center"
        }
        (true, Lang::Ru) => {
            "Уведомления: выключены (Не беспокоить)\nЛКМ: Не беспокоить · ПКМ: Центр уведомлений"
        }
        (false, Lang::En) => {
            "Notifications: Enabled\nLMB: Toggle DND · RMB: Notification Center"
        }
        (false, Lang::Ru) => {
            "Уведомления: включены\nЛКМ: Не беспокоить · ПКМ: Центр уведомлений"
        }
    }
}

fn update_dnd_button(btn: &Button, active: bool, lang: Lang) {
    btn.set_label(if active { DND_ICON_ON } else { DND_ICON_OFF });
    if active {
        btn.add_css_class("on");
    } else {
        btn.remove_css_class("on");
    }
    btn.set_tooltip_text(Some(dnd_tooltip(active, lang)));
}

#[derive(Debug, Clone, Copy)]
enum StaticTooltipKind {
    Launcher,
    Control,
    Power,
}

impl StaticTooltipKind {
    fn text(self, lang: Lang) -> &'static str {
        match (self, lang) {
            (Self::Launcher, Lang::En) => "LMB: Applications\nRMB: Clipboard",
            (Self::Launcher, Lang::Ru) => "ЛКМ: Приложения\nПКМ: Буфер обмена",
            (Self::Control, Lang::En) => {
                "Control Center (Super+A)\nAlso: click empty space on panel"
            }
            (Self::Control, Lang::Ru) => {
                "Центр управления (Super+A)\nТакже: клик по пустому месту панели"
            }
            (Self::Power, Lang::En) => "Power Menu",
            (Self::Power, Lang::Ru) => "Меню питания",
        }
    }
}

/// Registry and factory for all `inerium-bar` modules across monitor windows.
pub struct BarModules {
    workspaces: Rc<WorkspacesController>,
    clock: Rc<ClockController>,
    tray: Rc<TrayController>,
    notifications: Rc<notifications::NotificationsController>,
    dnd: Rc<DndController>,
    audio: Rc<audio::AudioController>,
    mpris: Rc<mpris::MprisController>,
    hwmon: Rc<hwmon::HwmonController>,
    battery: Rc<battery::BatteryController>,
    bluetooth: Rc<bluetooth::BluetoothController>,
    layout: Rc<layout::LayoutController>,
    network: Rc<network::NetworkController>,
    hotspot: Rc<hotspot::HotspotController>,
    custom: Rc<custom::CustomModulesController>,
    static_tooltips: RefCell<Vec<(glib::WeakRef<Widget>, StaticTooltipKind)>>,
    distro_glyph: RefCell<Option<(String, &'static str)>>,
}

impl BarModules {
    /// Initializes shared controllers for all bar modules.
    pub fn new(app: Application) -> Rc<Self> {
        let (layout_tx, layout_rx) = async_channel::unbounded();
        let workspaces = Rc::new(WorkspacesController::new(layout_tx.clone()));
        let layout = layout::LayoutController::new(layout_rx, layout_tx, workspaces.cmd_sender());
        let network = network::NetworkController::new();
        let hotspot = hotspot::HotspotController::new(Rc::downgrade(&network));

        Rc::new(Self {
            workspaces,
            clock: ClockController::new(app),
            tray: TrayController::new(),
            notifications: notifications::NotificationsController::new(),
            dnd: DndController::new(),
            audio: audio::AudioController::new(),
            mpris: mpris::MprisController::new(),
            hwmon: hwmon::HwmonController::new(),
            battery: battery::BatteryController::new(),
            bluetooth: bluetooth::BluetoothController::new(),
            layout,
            network,
            hotspot,
            custom: custom::CustomModulesController::new(),
            static_tooltips: RefCell::new(Vec::new()),
            distro_glyph: RefCell::new(None),
        })
    }

    /// Populates `left_box`, `center_box`, and `right_box` of a monitor window
    /// according to `ctx.resolved` and `ctx.config.groups`.
    pub fn attach_window(&self, ctx: &BarWindowContext) {
        self.static_tooltips
            .borrow_mut()
            .retain(|(w, _)| w.upgrade().is_some());

        self.attach_zone(ctx, &ctx.resolved.left, &ctx.left_box);
        self.attach_zone(ctx, &ctx.resolved.center, &ctx.center_box);
        self.attach_zone(ctx, &ctx.resolved.right, &ctx.right_box);
    }

    /// Refreshes localized tooltips on all static and DND module widgets.
    pub fn refresh_locale(&self) {
        let lang = Lang::get();
        let live: Vec<(Widget, StaticTooltipKind)> = {
            let mut st = self.static_tooltips.borrow_mut();
            st.retain(|(w, _)| w.upgrade().is_some());
            st.iter()
                .filter_map(|(w, kind)| w.upgrade().map(|widget| (widget, *kind)))
                .collect()
        };
        for (widget, kind) in live {
            widget.set_tooltip_text(Some(kind.text(lang)));
        }
        self.dnd.refresh_locale();
        self.notifications.refresh_locale();
        self.audio.refresh_locale();
        self.mpris.refresh_locale();
        self.hwmon.refresh_locale();
        self.battery.refresh_locale();
        self.bluetooth.refresh_locale();
        self.layout.refresh_locale();
        self.network.refresh_locale();
        self.hotspot.refresh_locale();
        self.clock.refresh_locale();
    }

    /// Handles `BarIpcCommand::Refresh(module)` requests.
    pub fn handle_refresh(&self, module: &str) {
        if let Some(id) = module.strip_prefix("custom/") {
            self.custom.trigger_refresh(id);
            return;
        }
        match module {
            "notifications" => self.notifications.trigger_refresh(),
            "dnd" => {
                self.dnd.trigger_refresh();
                self.notifications.trigger_refresh();
            }
            "audio" => self.audio.trigger_refresh(),
            "mpris" => self.mpris.trigger_refresh(),
            "hwmon" => self.hwmon.trigger_refresh(),
            "battery" => self.battery.trigger_refresh(),
            "bluetooth" => self.bluetooth.trigger_refresh(),
            "layout" => self.layout.trigger_refresh(),
            "network" => self.network.trigger_refresh(),
            "hotspot" => self.hotspot.trigger_refresh(),
            _ => {}
        }
    }

    /// Reconciles `[custom.<id>]` runners with the active bar configuration.
    pub fn sync_config(&self, config: &inerium_tools::bar::BarConfig) {
        self.custom.sync_config(&config.custom);
    }

    /// Triggers matching `[custom.<id>]` runners on `BarIpcCommand::Signal`.
    pub fn handle_signal(&self, sig: &str) {
        self.custom.handle_signal(sig);
    }

    fn attach_zone(&self, ctx: &BarWindowContext, tokens: &[String], zone_box: &GtkBox) {
        let entries = resolve_zone_entries(tokens, &ctx.config.groups);
        for entry in entries {
            match entry {
                ZoneEntry::Module(id) => {
                    self.attach_module(ctx, &id, zone_box, false);
                }
                ZoneEntry::Group { name, modules } => {
                    let group_orientation = if ctx.resolved.position.is_vertical() {
                        Orientation::Vertical
                    } else {
                        Orientation::Horizontal
                    };
                    let group_box = GtkBox::builder()
                        .orientation(group_orientation)
                        .css_classes(["bar-island", "group-island", &format!("group-{name}")])
                        .build();

                    let mut added = 0usize;
                    for id in modules {
                        if self.attach_module(ctx, &id, &group_box, true) {
                            added += 1;
                        }
                    }

                    if added > 0 {
                        zone_box.append(&group_box);
                    }
                }
            }
        }
    }

    fn attach_module(
        &self,
        ctx: &BarWindowContext,
        id: &str,
        container: &GtkBox,
        in_group: bool,
    ) -> bool {
        match id {
            "workspaces" => {
                self.workspaces
                    .attach(&ctx.connector, container, ctx.resolved.position.is_vertical());
                true
            }
            "clock" => {
                let margin = match ctx.resolved.position {
                    BarPosition::Top => ctx.resolved.margin_top,
                    BarPosition::Bottom => ctx.resolved.margin_bottom,
                    BarPosition::Left | BarPosition::Right => ctx.resolved.margin_x,
                };
                let bar_offset = ctx.resolved.height as i32 + margin + 6;
                self.clock
                    .attach(&ctx.monitor, container, ctx.resolved.position, bar_offset);
                true
            }
            "tray" => {
                self.tray.attach(
                    &ctx.window,
                    &ctx.monitor,
                    container,
                    ctx.resolved.position.is_vertical(),
                );
                true
            }
            "launcher" => {
                self.attach_launcher(ctx, container, in_group);
                true
            }
            "spacer" => {
                self.attach_spacer(ctx, container);
                true
            }
            "notifications" => {
                self.notifications.attach(ctx, container, in_group);
                true
            }
            "dnd" => {
                self.attach_dnd(ctx, container, in_group);
                true
            }
            "audio" => {
                self.audio.attach(ctx, container, in_group);
                true
            }
            "mpris" => {
                self.mpris.attach(ctx, container, in_group);
                true
            }
            "hwmon" => {
                self.hwmon.attach(ctx, container, in_group);
                true
            }
            "battery" => {
                self.battery.attach(ctx, container, in_group);
                true
            }
            "bluetooth" => {
                self.bluetooth.attach(ctx, container, in_group);
                true
            }
            "layout" => {
                self.layout.attach(ctx, container, in_group);
                true
            }
            "network" => {
                self.network.attach(ctx, container, in_group);
                true
            }
            "hotspot" => {
                self.hotspot.attach(ctx, container, in_group);
                true
            }
            "control" => {
                self.attach_control(ctx, container, in_group);
                true
            }
            "power" => {
                self.attach_power(ctx, container, in_group);
                true
            }
            id if id.starts_with("custom/") => {
                let custom_id = id.strip_prefix("custom/").unwrap_or("");
                if custom_id.is_empty() {
                    false
                } else {
                    self.custom.attach(custom_id, ctx, container, in_group)
                }
            }
            _ => false,
        }
    }

    fn distro_glyph(&self, configured: &str) -> &'static str {
        let mut cache = self.distro_glyph.borrow_mut();
        if let Some((ref key, glyph)) = *cache
            && key == configured
        {
            return glyph;
        }
        let glyph = inerium_tools::bar::resolve_effective_distro_glyph(configured);
        *cache = Some((configured.to_string(), glyph));
        glyph
    }

    fn register_static_tooltip(&self, widget: &impl IsA<Widget>, kind: StaticTooltipKind) {
        let widget_ref = widget.as_ref();
        widget_ref.set_tooltip_text(Some(kind.text(Lang::get())));
        self.static_tooltips
            .borrow_mut()
            .push((widget_ref.downgrade(), kind));
    }

    fn attach_launcher(&self, ctx: &BarWindowContext, container: &GtkBox, in_group: bool) {
        let glyph = self.distro_glyph(&ctx.config.bar.distro_icon);
        let btn = Button::builder()
            .label(glyph)
            .focusable(false)
            .css_classes([
                if in_group { "bar-item" } else { "bar-island" },
                "launcher-btn",
            ])
            .build();
        if !ctx.resolved.position.is_vertical() && is_wide_distro_glyph(glyph) {
            btn.add_css_class("launcher-wide");
        }
        self.register_static_tooltip(&btn, StaticTooltipKind::Launcher);

        let mod_cfg = ctx.config.modules.get("launcher").cloned();
        let lmb_cmd = mod_cfg
            .as_ref()
            .and_then(|c| c.on_click.clone())
            .unwrap_or_else(|| "inerium-ctl launcher drun".to_string());
        btn.connect_clicked(move |_| {
            ipc::spawn_shell_action(&lmb_cmd);
        });

        let rmb_cmd = mod_cfg
            .and_then(|c| c.on_click_right)
            .unwrap_or_else(|| "inerium-ctl launcher clipboard".to_string());
        let rmb = GestureClick::builder().button(3).build();
        rmb.connect_released(move |gesture, _, _, _| {
            gesture.set_state(gtk4::EventSequenceState::Claimed);
            ipc::spawn_shell_action(&rmb_cmd);
        });
        btn.add_controller(rmb);

        container.append(&btn);
    }

    fn attach_spacer(&self, ctx: &BarWindowContext, container: &GtkBox) {
        let spacer_orientation = if ctx.resolved.position.is_vertical() {
            Orientation::Vertical
        } else {
            Orientation::Horizontal
        };
        let spacer = GtkBox::builder()
            .orientation(spacer_orientation)
            .hexpand(true)
            .vexpand(true)
            .css_classes(["bar-spacer"])
            .build();

        let mod_cfg = ctx.config.modules.get("spacer").cloned();
        let window_weak = ctx.window.downgrade();
        let spacer_weak = spacer.downgrade();
        let connector = ctx.connector.clone();
        let resolved = ctx.resolved.clone();

        let click = GestureClick::builder().button(0).build();
        click.connect_released(move |gesture, _, local_x, local_y| {
            let button = gesture.current_button();
            if button != 1 && button != 3 {
                return;
            }
            gesture.set_state(gtk4::EventSequenceState::Claimed);

            if let Some(cmd) = action_for_button(mod_cfg.as_ref(), button) {
                ipc::spawn_shell_action(cmd);
                return;
            }

            let anchor = window_weak
                .upgrade()
                .zip(spacer_weak.upgrade())
                .and_then(|(w, s)| click_popup_anchor(&w, &s, local_x, local_y, &resolved));
            ipc::send_popup_command_anchored_async(
                "control",
                anchor,
                Some(&connector),
                resolved.position,
            );
        });
        spacer.add_controller(click);

        container.append(&spacer);
    }

    fn attach_dnd(&self, ctx: &BarWindowContext, container: &GtkBox, in_group: bool) {
        let btn = Button::builder()
            .focusable(false)
            .css_classes([if in_group { "bar-item" } else { "bar-island" }, "dnd-btn"])
            .build();
        self.dnd.register_button(&btn);

        let mod_cfg = ctx.config.modules.get("dnd").cloned();
        let lmb_cmd = mod_cfg.as_ref().and_then(|c| c.on_click.clone());
        let dnd_for_lmb = Rc::downgrade(&self.dnd);
        btn.connect_clicked(move |_| {
            if let Some(ref cmd) = lmb_cmd {
                ipc::spawn_shell_action(cmd);
            } else if let Some(dnd) = dnd_for_lmb.upgrade() {
                dnd.trigger_toggle();
            }
        });

        let rmb_cmd = mod_cfg.and_then(|c| c.on_click_right);
        let win_rmb = ctx.window.downgrade();
        let btn_rmb = btn.downgrade();
        let conn_rmb = ctx.connector.clone();
        let resolved_rmb = ctx.resolved.clone();
        let rmb = GestureClick::builder().button(3).build();
        rmb.connect_released(move |gesture, _, _, _| {
            gesture.set_state(gtk4::EventSequenceState::Claimed);
            if let Some(ref cmd) = rmb_cmd {
                ipc::spawn_shell_action(cmd);
                return;
            }
            let anchor = win_rmb
                .upgrade()
                .zip(btn_rmb.upgrade())
                .and_then(|(w, b)| widget_popup_anchor(&w, &b, &resolved_rmb));
            ipc::send_popup_command_anchored_async(
                "notifications",
                anchor,
                Some(&conn_rmb),
                resolved_rmb.position,
            );
        });
        btn.add_controller(rmb);

        container.append(&btn);
    }

    fn attach_control(&self, ctx: &BarWindowContext, container: &GtkBox, in_group: bool) {
        let btn = Button::builder()
            .label(CONTROL_ICON)
            .focusable(false)
            .css_classes([
                if in_group { "bar-item" } else { "bar-island" },
                "control-btn",
            ])
            .build();
        self.register_static_tooltip(&btn, StaticTooltipKind::Control);

        let mod_cfg = ctx.config.modules.get("control").cloned();
        let lmb_cmd = mod_cfg.as_ref().and_then(|c| c.on_click.clone());
        let win_lmb = ctx.window.downgrade();
        let btn_lmb = btn.downgrade();
        let conn_lmb = ctx.connector.clone();
        let resolved_lmb = ctx.resolved.clone();
        btn.connect_clicked(move |_| {
            if let Some(ref cmd) = lmb_cmd {
                ipc::spawn_shell_action(cmd);
                return;
            }
            let anchor = win_lmb
                .upgrade()
                .zip(btn_lmb.upgrade())
                .and_then(|(w, b)| widget_popup_anchor(&w, &b, &resolved_lmb));
            ipc::send_popup_command_anchored_async(
                "control",
                anchor,
                Some(&conn_lmb),
                resolved_lmb.position,
            );
        });

        let rmb_cmd = mod_cfg.and_then(|c| c.on_click_right);
        let win_rmb = ctx.window.downgrade();
        let btn_rmb = btn.downgrade();
        let conn_rmb = ctx.connector.clone();
        let resolved_rmb = ctx.resolved.clone();
        let rmb = GestureClick::builder().button(3).build();
        rmb.connect_released(move |gesture, _, _, _| {
            gesture.set_state(gtk4::EventSequenceState::Claimed);
            if let Some(ref cmd) = rmb_cmd {
                ipc::spawn_shell_action(cmd);
                return;
            }
            let anchor = win_rmb
                .upgrade()
                .zip(btn_rmb.upgrade())
                .and_then(|(w, b)| widget_popup_anchor(&w, &b, &resolved_rmb));
            ipc::send_popup_command_anchored_async(
                "control",
                anchor,
                Some(&conn_rmb),
                resolved_rmb.position,
            );
        });
        btn.add_controller(rmb);

        container.append(&btn);
    }

    fn attach_power(&self, ctx: &BarWindowContext, container: &GtkBox, in_group: bool) {
        let btn = Button::builder()
            .label(POWER_ICON)
            .focusable(false)
            .css_classes([
                if in_group { "bar-item" } else { "bar-island" },
                "power-btn",
            ])
            .build();
        self.register_static_tooltip(&btn, StaticTooltipKind::Power);

        let lmb_cmd = ctx
            .config
            .modules
            .get("power")
            .and_then(|c| c.on_click.clone());
        let connector = ctx.connector.clone();
        let edge = ctx.resolved.position;
        btn.connect_clicked(move |_| {
            if let Some(ref cmd) = lmb_cmd {
                ipc::spawn_shell_action(cmd);
            } else {
                ipc::send_popup_command_async("power", None, Some(&connector), edge);
            }
        });

        container.append(&btn);
    }
}

/// Returns `true` for wide Nerd Font distro glyphs that need extra right padding.
pub fn is_wide_distro_glyph(glyph: &str) -> bool {
    matches!(glyph, "" | "" | "" | "" | "" | "")
}

fn action_for_button(cfg: Option<&BuiltinModuleConfig>, button: u32) -> Option<&str> {
    let cfg = cfg?;
    match button {
        1 => cfg.on_click.as_deref(),
        3 => cfg.on_click_right.as_deref(),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_zone_entries_expands_groups_and_blocks_nesting() {
        let mut groups = BTreeMap::new();
        groups.insert(
            "session".to_string(),
            BarGroupConfig {
                modules: vec![
                    "dnd".to_string(),
                    "group/nested".to_string(),
                    "control".to_string(),
                    "  ".to_string(),
                    "power".to_string(),
                ],
            },
        );
        groups.insert(
            "empty".to_string(),
            BarGroupConfig {
                modules: vec!["group/cycle".to_string(), "".to_string()],
            },
        );

        let tokens = vec![
            "launcher".to_string(),
            "  ".to_string(),
            "group/missing".to_string(),
            "group/empty".to_string(),
            "group/session".to_string(),
            "spacer".to_string(),
        ];

        let resolved = resolve_zone_entries(&tokens, &groups);
        assert_eq!(
            resolved,
            vec![
                ZoneEntry::Module("launcher".to_string()),
                ZoneEntry::Group {
                    name: "session".to_string(),
                    modules: vec![
                        "dnd".to_string(),
                        "control".to_string(),
                        "power".to_string(),
                    ],
                },
                ZoneEntry::Module("spacer".to_string()),
            ]
        );
    }

    #[test]
    fn compute_monitor_x_rounds_correctly() {
        assert_eq!(compute_monitor_x(8, 120.4, 15.0), 143);
        assert_eq!(compute_monitor_x(8, 120.6, 15.2), 144);
        assert_eq!(compute_monitor_x(0, 0.0, 0.0), 0);
    }

    #[test]
    fn compute_monitor_y_rounds_correctly() {
        assert_eq!(compute_monitor_y(4, 210.4, 16.0), 230);
        assert_eq!(compute_monitor_y(4, 210.6, 16.2), 231);
        assert_eq!(compute_monitor_y(0, 0.0, 0.0), 0);
    }

    #[test]
    fn is_wide_distro_glyph_matches_wide_icons_only() {
        for wide in ["", "", "", "", "", ""] {
            assert!(is_wide_distro_glyph(wide), "expected wide: {wide}");
        }
        for normal in ["", "󰣇", "", "", "", ""] {
            assert!(!is_wide_distro_glyph(normal), "expected normal: {normal}");
        }
    }
}
