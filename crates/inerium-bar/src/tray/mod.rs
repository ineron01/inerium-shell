pub mod backend;
pub mod icon;
pub mod menu;

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::rc::{Rc, Weak};

use gdk4::prelude::*;
use gtk4::prelude::*;
use gtk4::{ApplicationWindow, Box as GtkBox, Button, GestureClick, Image, Orientation};
use system_tray::client::UpdateEvent;
use system_tray::data::apply_menu_diffs;
use system_tray::item::{Status, StatusNotifierItem};
use system_tray::menu::TrayMenu;
use tokio::sync::mpsc::UnboundedSender;

use self::backend::{TrayCommand, TrayEvent, TraySnapshotItem, spawn_tray_backend};
use self::icon::resolve_tray_icon;
use self::menu::{TrayPopoverSlot, build_gio_menu};

struct TrayItemState {
    item: StatusNotifierItem,
    menu: Option<TrayMenu>,
    icon_rev: u64,
    meta_rev: u64,
    menu_rev: u64,
}

impl TrayItemState {
    fn new(item: StatusNotifierItem, menu: Option<TrayMenu>) -> Self {
        Self {
            item,
            menu,
            icon_rev: 1,
            meta_rev: 1,
            menu_rev: 1,
        }
    }
}

struct TrayItemWidget {
    button: Button,
    image: Image,
    popover: Rc<RefCell<Option<TrayPopoverSlot>>>,
    last_icon_rev: u64,
    last_meta_rev: u64,
    last_menu_rev: u64,
}

struct MonitorTrayView {
    window: glib::WeakRef<ApplicationWindow>,
    tray_box: glib::WeakRef<GtkBox>,
    scale_factor: i32,
    open_menus: Rc<Cell<u32>>,
    widgets: HashMap<String, TrayItemWidget>,
    last_order: Vec<String>,
}

struct TrayInner {
    items: BTreeMap<String, TrayItemState>,
    views: Vec<MonitorTrayView>,
    cmd_tx: UnboundedSender<TrayCommand>,
}

/// Manages the shared SNI + DBusMenu tray state and per-monitor `.tray-box` islands.
pub struct TrayController {
    inner: Rc<RefCell<TrayInner>>,
    cmd_tx: Option<UnboundedSender<TrayCommand>>,
}

impl Drop for TrayController {
    fn drop(&mut self) {
        if let Some(tx) = self.cmd_tx.take() {
            let _ = tx.send(TrayCommand::Shutdown);
        }

        let popovers = {
            let mut st = self.inner.borrow_mut();
            let mut popovers = Vec::new();
            for view in &mut st.views {
                for (_, widget) in view.widgets.drain() {
                    if let Some(slot) = widget.popover.borrow_mut().take() {
                        popovers.push(slot);
                    }
                }
            }
            st.views.clear();
            popovers
        };

        for slot in popovers {
            slot.teardown();
        }
    }
}

impl TrayController {
    /// Starts the background Tokio SNI/DBusMenu backend and subscribes to events on the GTK thread.
    pub fn new() -> Rc<Self> {
        let handle = spawn_tray_backend();
        let inner = Rc::new(RefCell::new(TrayInner {
            items: BTreeMap::new(),
            views: Vec::new(),
            cmd_tx: handle.cmd_tx.clone(),
        }));

        let weak_inner: Weak<RefCell<TrayInner>> = Rc::downgrade(&inner);
        let event_rx = handle.event_rx;
        glib::spawn_future_local(async move {
            while let Ok(event) = event_rx.recv().await {
                let Some(strong) = weak_inner.upgrade() else {
                    break;
                };
                handle_tray_event(&strong, event);
            }
        });

        Rc::new(Self {
            inner,
            cmd_tx: Some(handle.cmd_tx),
        })
    }

    /// Attaches a `.tray-box` island to `right_box` for the given `window` and `monitor`.
    pub fn attach(
        &self,
        window: &ApplicationWindow,
        monitor: &gdk4::Monitor,
        right_box: &GtkBox,
        vertical: bool,
    ) {
        let orientation = if vertical {
            Orientation::Vertical
        } else {
            Orientation::Horizontal
        };
        let tray_box = GtkBox::builder()
            .orientation(orientation)
            .spacing(6)
            .css_classes(["bar-island", "tray-box"])
            .visible(false)
            .build();
        right_box.append(&tray_box);

        let view = MonitorTrayView {
            window: window.downgrade(),
            tray_box: tray_box.downgrade(),
            scale_factor: monitor.scale_factor().max(1),
            open_menus: Rc::new(Cell::new(0)),
            widgets: HashMap::new(),
            last_order: Vec::new(),
        };

        {
            let mut st = self.inner.borrow_mut();
            st.views.retain(|v| v.tray_box.upgrade().is_some());
            st.views.push(view);
        }

        sync_all_views(&self.inner);
    }
}

fn handle_tray_event(inner: &Rc<RefCell<TrayInner>>, event: TrayEvent) {
    match event {
        TrayEvent::Snapshot(snapshot) => {
            apply_snapshot(inner, snapshot);
            sync_all_views(inner);
        }
        TrayEvent::Add(addr, item) => {
            {
                let mut st = inner.borrow_mut();
                st.items.insert(addr, TrayItemState::new(*item, None));
            }
            sync_all_views(inner);
        }
        TrayEvent::Update(addr, upd) => {
            let changed = {
                let mut st = inner.borrow_mut();
                if let Some(entry) = st.items.get_mut(&addr) {
                    apply_update(entry, upd);
                    true
                } else {
                    false
                }
            };
            if changed {
                sync_all_views(inner);
            }
        }
        TrayEvent::Remove(addr) => {
            {
                let mut st = inner.borrow_mut();
                st.items.remove(&addr);
            }
            sync_all_views(inner);
        }
    }
}

fn apply_snapshot(inner: &Rc<RefCell<TrayInner>>, snapshot: Vec<TraySnapshotItem>) {
    let mut st = inner.borrow_mut();
    st.items.clear();
    for (addr, item, menu) in snapshot {
        st.items.insert(addr, TrayItemState::new(item, menu));
    }
}

fn apply_update(entry: &mut TrayItemState, upd: UpdateEvent) {
    match upd {
        UpdateEvent::AttentionIcon(icon_name) => {
            entry.item.attention_icon_name = icon_name;
            entry.icon_rev = entry.icon_rev.wrapping_add(1);
        }
        UpdateEvent::Icon {
            icon_name,
            icon_pixmap,
        } => {
            entry.item.icon_name = icon_name;
            entry.item.icon_pixmap = icon_pixmap;
            entry.icon_rev = entry.icon_rev.wrapping_add(1);
        }
        UpdateEvent::OverlayIcon(icon_name) => {
            entry.item.overlay_icon_name = icon_name;
            entry.icon_rev = entry.icon_rev.wrapping_add(1);
        }
        UpdateEvent::Status(status) => {
            entry.item.status = status;
            entry.icon_rev = entry.icon_rev.wrapping_add(1);
            entry.meta_rev = entry.meta_rev.wrapping_add(1);
        }
        UpdateEvent::Title(title) => {
            entry.item.title = title;
            entry.meta_rev = entry.meta_rev.wrapping_add(1);
        }
        UpdateEvent::Tooltip(tooltip) => {
            entry.item.tool_tip = tooltip;
            entry.meta_rev = entry.meta_rev.wrapping_add(1);
        }
        UpdateEvent::Menu(tray_menu) => {
            entry.menu = Some(tray_menu);
            entry.menu_rev = entry.menu_rev.wrapping_add(1);
        }
        UpdateEvent::MenuConnect(menu_path) => {
            entry.item.menu = Some(menu_path);
            entry.menu_rev = entry.menu_rev.wrapping_add(1);
        }
        UpdateEvent::MenuDiff(diffs) => {
            if let Some(menu) = entry.menu.as_mut() {
                apply_menu_diffs(menu, &diffs);
                entry.menu_rev = entry.menu_rev.wrapping_add(1);
            }
        }
    }
}

fn format_tooltip(item: &StatusNotifierItem) -> String {
    if let Some(tt) = &item.tool_tip {
        let title = tt.title.trim();
        let desc = tt.description.trim();
        match (title.is_empty(), desc.is_empty()) {
            (false, false) => return format!("{title}\n{desc}"),
            (false, true) => return title.to_string(),
            (true, false) => return desc.to_string(),
            (true, true) => {}
        }
    }

    if let Some(title) = item.title.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        return title.to_string();
    }

    item.id.clone()
}

/// Reconciles all active monitor tray views with `items` without holding `RefCell` borrows
/// across GTK widget teardown or popup/menu operations.
fn sync_all_views(inner: &Rc<RefCell<TrayInner>>) {
    let mut popovers_to_teardown: Vec<TrayPopoverSlot> = Vec::new();
    let mut widgets_to_remove: Vec<(GtkBox, Button)> = Vec::new();

    {
        let mut st = inner.borrow_mut();
        st.views.retain(|v| v.tray_box.upgrade().is_some());

        let visible_keys: Vec<String> = st
            .items
            .iter()
            .filter(|(_, state)| state.item.status != Status::Passive)
            .map(|(addr, _)| addr.clone())
            .collect();

        let cmd_tx = st.cmd_tx.clone();

        // Split borrows across disjoint fields of TrayInner.
        let st_mut = &mut *st;
        let items_ref = &st_mut.items;
        let views_mut = &mut st_mut.views;

        for view in views_mut.iter_mut() {
            let Some(tray_box) = view.tray_box.upgrade() else {
                continue;
            };

            // Collect widgets whose items disappeared or became Passive.
            let stale_keys: Vec<String> = view
                .widgets
                .keys()
                .filter(|k| {
                    items_ref
                        .get(*k)
                        .is_none_or(|state| state.item.status == Status::Passive)
                })
                .cloned()
                .collect();

            for key in stale_keys {
                if let Some(widget) = view.widgets.remove(&key) {
                    if let Some(slot) = widget.popover.borrow_mut().take() {
                        popovers_to_teardown.push(slot);
                    }
                    widgets_to_remove.push((tray_box.clone(), widget.button));
                }
            }

            // Ensure widgets exist for all visible items and update their state.
            let mut added_widget = false;
            for addr in &visible_keys {
                let Some(state) = items_ref.get(addr) else {
                    continue;
                };

                let widget = view.widgets.entry(addr.clone()).or_insert_with(|| {
                    added_widget = true;
                    create_tray_item_widget(
                        addr,
                        inner,
                        &view.window,
                        &view.open_menus,
                        &cmd_tx,
                    )
                });

                update_tray_item_widget(
                    addr,
                    widget,
                    state,
                    view.scale_factor,
                    &view.window,
                    &view.open_menus,
                    &cmd_tx,
                    &mut popovers_to_teardown,
                );

                if widget.button.parent().is_none() {
                    tray_box.append(&widget.button);
                    added_widget = true;
                }
            }

            if added_widget || view.last_order != visible_keys {
                let mut prev_button: Option<Button> = None;
                for addr in &visible_keys {
                    if let Some(widget) = view.widgets.get(addr) {
                        tray_box.reorder_child_after(&widget.button, prev_button.as_ref());
                        prev_button = Some(widget.button.clone());
                    }
                }
                view.last_order = visible_keys.clone();
            }

            tray_box.set_visible(!visible_keys.is_empty());
        }
    }

    for slot in popovers_to_teardown {
        slot.teardown();
    }
    for (tray_box, button) in widgets_to_remove {
        tray_box.remove(&button);
    }
}

fn create_tray_item_widget(
    address: &str,
    inner: &Rc<RefCell<TrayInner>>,
    window: &glib::WeakRef<ApplicationWindow>,
    open_menus: &Rc<Cell<u32>>,
    cmd_tx: &UnboundedSender<TrayCommand>,
) -> TrayItemWidget {
    let image = Image::new();
    image.set_pixel_size(icon::TRAY_ICON_SIZE);

    let button = Button::builder()
        .child(&image)
        .css_classes(["tray-item"])
        .focusable(false)
        .build();

    let popover: Rc<RefCell<Option<TrayPopoverSlot>>> = Rc::new(RefCell::new(None));

    let popover_destroy = Rc::clone(&popover);
    button.connect_destroy(move |_| {
        let slot = popover_destroy.borrow_mut().take();
        if let Some(slot) = slot {
            slot.teardown();
        }
    });

    let addr_lmb = address.to_string();
    let weak_inner_lmb = Rc::downgrade(inner);
    let popover_lmb = Rc::clone(&popover);
    let tx_lmb = cmd_tx.clone();
    let win_lmb = window.clone();
    let open_menus_lmb = Rc::clone(open_menus);
    let btn_weak_lmb = button.downgrade();

    button.connect_clicked(move |_| {
        let Some(strong) = weak_inner_lmb.upgrade() else {
            return;
        };

        let (item_is_menu, menu_path, has_menu) = {
            let st = strong.borrow();
            let Some(state) = st.items.get(&addr_lmb) else {
                return;
            };
            (
                state.item.item_is_menu,
                state.item.menu.clone(),
                state.menu.is_some(),
            )
        };

        if item_is_menu {
            open_item_menu(
                &addr_lmb,
                menu_path.as_deref(),
                has_menu,
                &popover_lmb,
                &tx_lmb,
                &strong,
                &btn_weak_lmb,
                &win_lmb,
                &open_menus_lmb,
            );
        } else {
            let _ = tx_lmb.send(TrayCommand::Activate {
                address: addr_lmb.clone(),
                x: 0,
                y: 0,
            });
        }
    });

    let mmb_gesture = GestureClick::builder().button(2).build();
    let addr_mmb = address.to_string();
    let tx_mmb = cmd_tx.clone();
    mmb_gesture.connect_released(move |_, _, _, _| {
        let _ = tx_mmb.send(TrayCommand::SecondaryActivate {
            address: addr_mmb.clone(),
            x: 0,
            y: 0,
        });
    });
    button.add_controller(mmb_gesture);

    let rmb_gesture = GestureClick::builder().button(3).build();
    let addr_rmb = address.to_string();
    let weak_inner_rmb = Rc::downgrade(inner);
    let popover_rmb = Rc::clone(&popover);
    let tx_rmb = cmd_tx.clone();
    let win_rmb = window.clone();
    let open_menus_rmb = Rc::clone(open_menus);
    let btn_weak_rmb = button.downgrade();

    rmb_gesture.connect_released(move |_, _, _, _| {
        let Some(strong) = weak_inner_rmb.upgrade() else {
            return;
        };

        let (menu_path, has_menu) = {
            let st = strong.borrow();
            let Some(state) = st.items.get(&addr_rmb) else {
                return;
            };
            (state.item.menu.clone(), state.menu.is_some())
        };

        open_item_menu(
            &addr_rmb,
            menu_path.as_deref(),
            has_menu,
            &popover_rmb,
            &tx_rmb,
            &strong,
            &btn_weak_rmb,
            &win_rmb,
            &open_menus_rmb,
        );
    });
    button.add_controller(rmb_gesture);

    TrayItemWidget {
        button,
        image,
        popover,
        last_icon_rev: 0,
        last_meta_rev: 0,
        last_menu_rev: 0,
    }
}

#[allow(clippy::too_many_arguments)]
fn open_item_menu(
    address: &str,
    menu_path: Option<&str>,
    has_menu: bool,
    popover_cell: &Rc<RefCell<Option<TrayPopoverSlot>>>,
    cmd_tx: &UnboundedSender<TrayCommand>,
    inner: &Rc<RefCell<TrayInner>>,
    btn_weak: &glib::WeakRef<Button>,
    window: &glib::WeakRef<ApplicationWindow>,
    open_menus: &Rc<Cell<u32>>,
) {
    if let Some(path) = menu_path {
        let _ = cmd_tx.send(TrayCommand::AboutToShow {
            address: address.to_string(),
            menu_path: path.to_string(),
            id: 0,
        });
    }

    if !has_menu {
        return;
    }

    // Ensure popover exists if menu arrived before slot creation.
    if popover_cell.borrow().is_none()
        && let Some(btn) = btn_weak.upgrade()
    {
        let menu_opt = {
            let st = inner.borrow();
            st.items.get(address).and_then(|s| s.menu.clone())
        };
        if let Some(tray_menu) = menu_opt {
            let path = menu_path.unwrap_or("/MenuBar");
            let (gio_menu, actions) = build_gio_menu(&tray_menu, address, path, cmd_tx);
            btn.insert_action_group("tray", Some(&actions));
            let slot = TrayPopoverSlot::new(&btn, window, open_menus, &gio_menu);
            *popover_cell.borrow_mut() = Some(slot);
        }
    }

    // Pop up outside any RefCell borrow of TrayInner and popover_cell.
    let slot = popover_cell.borrow().clone();
    if let Some(slot) = slot {
        slot.popup();
    }
}

#[allow(clippy::too_many_arguments)]
fn update_tray_item_widget(
    address: &str,
    widget: &mut TrayItemWidget,
    state: &TrayItemState,
    scale_factor: i32,
    window: &glib::WeakRef<ApplicationWindow>,
    open_menus: &Rc<Cell<u32>>,
    cmd_tx: &UnboundedSender<TrayCommand>,
    popovers_to_teardown: &mut Vec<TrayPopoverSlot>,
) {
    if widget.last_icon_rev != state.icon_rev {
        resolve_tray_icon(&widget.image, &state.item, scale_factor);
        widget.last_icon_rev = state.icon_rev;
    }

    if widget.last_meta_rev != state.meta_rev {
        let tooltip = format_tooltip(&state.item);
        widget.button.set_tooltip_text(Some(&tooltip));

        if state.item.status == Status::NeedsAttention {
            widget.button.add_css_class("needs-attention");
        } else {
            widget.button.remove_css_class("needs-attention");
        }
        widget.last_meta_rev = state.meta_rev;
    }

    if widget.last_menu_rev != state.menu_rev {
        if let Some(tray_menu) = &state.menu {
            let menu_path = state.item.menu.as_deref().unwrap_or("/MenuBar");
            let (gio_menu, actions) = build_gio_menu(tray_menu, address, menu_path, cmd_tx);
            widget.button.insert_action_group("tray", Some(&actions));

            let mut slot_guard = widget.popover.borrow_mut();
            if let Some(existing) = slot_guard.as_ref() {
                existing.set_menu_model(&gio_menu);
            } else {
                *slot_guard = Some(TrayPopoverSlot::new(
                    &widget.button,
                    window,
                    open_menus,
                    &gio_menu,
                ));
            }
        } else if let Some(old_slot) = widget.popover.borrow_mut().take() {
            widget
                .button
                .insert_action_group("tray", gio::ActionGroup::NONE);
            popovers_to_teardown.push(old_slot);
        }
        widget.last_menu_rev = state.menu_rev;
    }
}
