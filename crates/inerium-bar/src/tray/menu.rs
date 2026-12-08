use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gio::prelude::*;
use gtk4::prelude::*;
use gtk4::{ApplicationWindow, PopoverMenu, Widget};
use gtk4_layer_shell::{KeyboardMode, LayerShell};
use system_tray::menu::{MenuItem, MenuType, ToggleState, ToggleType, TrayMenu};
use tokio::sync::mpsc::UnboundedSender;

use super::backend::TrayCommand;

/// Pure normalized representation of a `DBusMenu` entry for building `gio::Menu` and testing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NormalizedEntry {
    Item {
        id: i32,
        label: String,
        enabled: bool,
        toggle: Option<bool>,
    },
    Submenu {
        label: String,
        enabled: bool,
        sections: Vec<Vec<NormalizedEntry>>,
    },
}

/// Normalizes a slice of `MenuItem`s into visible, separator-delimited sections.
pub fn normalize_menu_sections(items: &[MenuItem]) -> Vec<Vec<NormalizedEntry>> {
    let mut sections: Vec<Vec<NormalizedEntry>> = Vec::new();
    let mut current: Vec<NormalizedEntry> = Vec::new();

    for item in items {
        if !item.visible {
            continue;
        }

        if item.menu_type == MenuType::Separator {
            if !current.is_empty() {
                sections.push(std::mem::take(&mut current));
            }
            continue;
        }

        let label = item.label.clone().unwrap_or_default();
        let is_submenu = !item.submenu.is_empty()
            || item.children_display.as_deref() == Some("submenu");

        if is_submenu {
            let sub_sections = normalize_menu_sections(&item.submenu);
            if !sub_sections.is_empty() {
                current.push(NormalizedEntry::Submenu {
                    label,
                    enabled: item.enabled,
                    sections: sub_sections,
                });
            }
        } else {
            let toggle = match item.toggle_type {
                ToggleType::Checkmark | ToggleType::Radio => {
                    Some(item.toggle_state == ToggleState::On)
                }
                ToggleType::CannotBeToggled => None,
            };
            current.push(NormalizedEntry::Item {
                id: item.id,
                label,
                enabled: item.enabled,
                toggle,
            });
        }
    }

    if !current.is_empty() {
        sections.push(current);
    }

    sections
}

/// Builds a `gio::Menu` and `gio::SimpleActionGroup` (prefix `"tray"`) from `TrayMenu`.
pub fn build_gio_menu(
    tray_menu: &TrayMenu,
    address: &str,
    menu_path: &str,
    cmd_tx: &UnboundedSender<TrayCommand>,
) -> (gio::Menu, gio::SimpleActionGroup) {
    let sections = normalize_menu_sections(&tray_menu.submenus);
    let root_menu = gio::Menu::new();
    let actions = gio::SimpleActionGroup::new();
    let mut seq: usize = 0;

    populate_sections(
        &root_menu,
        &actions,
        &sections,
        address,
        menu_path,
        cmd_tx,
        &mut seq,
    );

    (root_menu, actions)
}

fn populate_sections(
    target_menu: &gio::Menu,
    actions: &gio::SimpleActionGroup,
    sections: &[Vec<NormalizedEntry>],
    address: &str,
    menu_path: &str,
    cmd_tx: &UnboundedSender<TrayCommand>,
    seq: &mut usize,
) {
    for section in sections {
        let section_menu = gio::Menu::new();
        for entry in section {
            match entry {
                NormalizedEntry::Item {
                    id,
                    label,
                    enabled,
                    toggle,
                } => {
                    *seq += 1;
                    let action_name = format!("item_{}_{}", id, *seq);
                    let action = match toggle {
                        Some(is_on) => {
                            gio::SimpleAction::new_stateful(&action_name, None, &is_on.to_variant())
                        }
                        None => gio::SimpleAction::new(&action_name, None),
                    };
                    action.set_enabled(*enabled);

                    let tx = cmd_tx.clone();
                    let addr = address.to_string();
                    let path = menu_path.to_string();
                    let submenu_id = *id;
                    action.connect_activate(move |_, _| {
                        let _ = tx.send(TrayCommand::MenuItemClick {
                            address: addr.clone(),
                            menu_path: path.clone(),
                            submenu_id,
                        });
                    });

                    actions.add_action(&action);
                    let full_action = format!("tray.{action_name}");
                    section_menu.append(Some(label), Some(&full_action));
                }
                NormalizedEntry::Submenu {
                    label,
                    enabled,
                    sections: sub_sections,
                } => {
                    if *enabled {
                        let sub_menu = gio::Menu::new();
                        populate_sections(
                            &sub_menu,
                            actions,
                            sub_sections,
                            address,
                            menu_path,
                            cmd_tx,
                            seq,
                        );
                        section_menu.append_submenu(Some(label), &sub_menu);
                    } else {
                        *seq += 1;
                        let action_name = format!("disabled_sub_{}", *seq);
                        let action = gio::SimpleAction::new(&action_name, None);
                        action.set_enabled(false);
                        actions.add_action(&action);
                        let full_action = format!("tray.{action_name}");
                        section_menu.append(Some(label), Some(&full_action));
                    }
                }
            }
        }
        target_menu.append_section(None, &section_menu);
    }
}

const POPOVER_SAFE_PAD: f64 = 32.0;
const POPOVER_TOP_SAFE_PAD: f64 = 40.0;
const POPOVER_OPEN_GRACE: Duration = Duration::from_millis(250);
const POPOVER_LEAVE_DELAY: Duration = Duration::from_millis(220);

/// Returns whether `(x, y)` lies inside the popover bounds extended by `pad` and `top_pad`.
pub fn is_popover_point_inside(
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    pad: f64,
    top_pad: f64,
) -> bool {
    x >= -pad && x <= width + pad && y >= -top_pad && y <= height + pad
}

/// Manages a `PopoverMenu` attached to a tray button, including `KeyboardMode` ref-counting.
#[derive(Clone)]
pub struct TrayPopoverSlot {
    popover: PopoverMenu,
    is_open: Rc<Cell<bool>>,
    opened_at: Rc<Cell<Instant>>,
    close_timer: Rc<RefCell<Option<glib::SourceId>>>,
    open_count: Rc<Cell<u32>>,
    window: glib::WeakRef<ApplicationWindow>,
}

impl TrayPopoverSlot {
    /// Creates and parents a new `PopoverMenu` on `parent`, wiring `KeyboardMode` management.
    pub fn new(
        parent: &impl IsA<Widget>,
        window: &glib::WeakRef<ApplicationWindow>,
        open_count: &Rc<Cell<u32>>,
        menu: &gio::Menu,
    ) -> Self {
        let popover = PopoverMenu::from_model(Some(menu));
        popover.add_css_class("tray-popover");
        popover.set_has_arrow(false);
        popover.set_parent(parent);

        let is_open = Rc::new(Cell::new(false));
        let opened_at = Rc::new(Cell::new(Instant::now()));
        let close_timer: Rc<RefCell<Option<glib::SourceId>>> = Rc::new(RefCell::new(None));

        let motion = gtk4::EventControllerMotion::builder()
            .propagation_phase(gtk4::PropagationPhase::Capture)
            .build();

        let is_open_enter = Rc::clone(&is_open);
        let opened_enter = Rc::clone(&opened_at);
        let timer_enter = Rc::clone(&close_timer);
        let weak_enter = popover.downgrade();
        motion.connect_enter(move |_, x, y| {
            handle_popover_pointer(
                x,
                y,
                &weak_enter,
                &is_open_enter,
                &opened_enter,
                &timer_enter,
            );
        });

        let is_open_motion = Rc::clone(&is_open);
        let opened_motion = Rc::clone(&opened_at);
        let timer_motion = Rc::clone(&close_timer);
        let weak_motion = popover.downgrade();
        motion.connect_motion(move |_, x, y| {
            handle_popover_pointer(
                x,
                y,
                &weak_motion,
                &is_open_motion,
                &opened_motion,
                &timer_motion,
            );
        });

        let is_open_leave = Rc::clone(&is_open);
        let opened_leave = Rc::clone(&opened_at);
        let timer_leave = Rc::clone(&close_timer);
        let weak_leave = popover.downgrade();
        motion.connect_leave(move |_| {
            if is_open_leave.get() && opened_leave.get().elapsed() >= POPOVER_OPEN_GRACE {
                schedule_close_timer(&timer_leave, &weak_leave);
            }
        });
        popover.add_controller(motion);

        let is_open_closed = Rc::clone(&is_open);
        let timer_closed = Rc::clone(&close_timer);
        let count_closed = Rc::clone(open_count);
        let win_closed = window.clone();

        popover.connect_closed(move |_| {
            cancel_close_timer(&timer_closed);
            if is_open_closed.replace(false) {
                decrement_keyboard_mode(&win_closed, &count_closed);
            }
        });

        Self {
            popover,
            is_open,
            opened_at,
            close_timer,
            open_count: Rc::clone(open_count),
            window: window.clone(),
        }
    }

    /// Replaces the menu model on the existing popover.
    pub fn set_menu_model(&self, menu: &gio::Menu) {
        self.popover.set_menu_model(Some(menu));
    }

    /// Opens the popover and sets `KeyboardMode::OnDemand` on the bar window.
    pub fn popup(&self) {
        self.opened_at.set(Instant::now());
        cancel_close_timer(&self.close_timer);
        if !self.is_open.replace(true) {
            let next = self.open_count.get().saturating_add(1);
            self.open_count.set(next);
            if let Some(win) = self.window.upgrade() {
                win.set_keyboard_mode(KeyboardMode::OnDemand);
            }
        }
        self.popover.popup();
    }

    /// Closes if open and detaches the popover from its parent widget.
    pub fn teardown(&self) {
        cancel_close_timer(&self.close_timer);
        if self.is_open.replace(false) {
            self.popover.popdown();
            decrement_keyboard_mode(&self.window, &self.open_count);
        }
        if self.popover.parent().is_some() {
            self.popover.unparent();
        }
    }
}

fn handle_popover_pointer(
    x: f64,
    y: f64,
    weak_popover: &glib::WeakRef<PopoverMenu>,
    is_open: &Rc<Cell<bool>>,
    opened_at: &Rc<Cell<Instant>>,
    timer_cell: &Rc<RefCell<Option<glib::SourceId>>>,
) {
    let Some(pop) = weak_popover.upgrade() else {
        return;
    };
    let width = f64::from(pop.width());
    let height = f64::from(pop.height());
    if width > 0.0 && height > 0.0 {
        if is_popover_point_inside(x, y, width, height, POPOVER_SAFE_PAD, POPOVER_TOP_SAFE_PAD) {
            cancel_close_timer(timer_cell);
        } else if is_open.get() && opened_at.get().elapsed() >= POPOVER_OPEN_GRACE {
            schedule_close_timer(timer_cell, weak_popover);
        }
    }
}

fn schedule_close_timer(
    timer_cell: &Rc<RefCell<Option<glib::SourceId>>>,
    weak_popover: &glib::WeakRef<PopoverMenu>,
) {
    if timer_cell.borrow().is_some() {
        return;
    }
    let timer_fire = Rc::clone(timer_cell);
    let weak_fire = weak_popover.clone();
    let source_id = glib::timeout_add_local_once(POPOVER_LEAVE_DELAY, move || {
        *timer_fire.borrow_mut() = None;
        if let Some(pop) = weak_fire.upgrade() {
            pop.popdown();
        }
    });
    *timer_cell.borrow_mut() = Some(source_id);
}

fn cancel_close_timer(timer_cell: &Rc<RefCell<Option<glib::SourceId>>>) {
    let source_id = timer_cell.borrow_mut().take();
    if let Some(id) = source_id {
        id.remove();
    }
}

fn decrement_keyboard_mode(window: &glib::WeakRef<ApplicationWindow>, open_count: &Rc<Cell<u32>>) {
    let next = open_count.get().saturating_sub(1);
    open_count.set(next);
    if next == 0
        && let Some(win) = window.upgrade()
    {
        win.set_keyboard_mode(KeyboardMode::None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_popover_point_inside_checks_pads_and_top_pad() {
        let (w, h, pad, top_pad) = (200.0, 300.0, 32.0, 40.0);
        assert!(is_popover_point_inside(100.0, 150.0, w, h, pad, top_pad));
        assert!(is_popover_point_inside(-32.0, -40.0, w, h, pad, top_pad));
        assert!(is_popover_point_inside(232.0, 332.0, w, h, pad, top_pad));
        assert!(!is_popover_point_inside(-32.1, 100.0, w, h, pad, top_pad));
        assert!(!is_popover_point_inside(232.1, 100.0, w, h, pad, top_pad));
        assert!(!is_popover_point_inside(100.0, -40.1, w, h, pad, top_pad));
        assert!(!is_popover_point_inside(100.0, 332.1, w, h, pad, top_pad));
    }

    fn item(id: i32, label: &str) -> MenuItem {
        MenuItem {
            id,
            menu_type: MenuType::Standard,
            label: Some(label.to_string()),
            enabled: true,
            visible: true,
            ..Default::default()
        }
    }

    fn separator(id: i32) -> MenuItem {
        MenuItem {
            id,
            menu_type: MenuType::Separator,
            visible: true,
            ..Default::default()
        }
    }

    #[test]
    fn normalizes_separators_and_filters_invisible() {
        let mut hidden = item(2, "Hidden");
        hidden.visible = false;

        let mut hidden_sep = separator(3);
        hidden_sep.visible = false;

        let items = vec![
            separator(0), // leading separator ignored
            item(1, "Open"),
            hidden,
            hidden_sep,
            separator(4),
            separator(5), // consecutive separator collapsed
            item(6, "Quit"),
            separator(7), // trailing separator ignored
        ];

        let sections = normalize_menu_sections(&items);
        assert_eq!(sections.len(), 2);
        assert_eq!(
            sections.first(),
            Some(&vec![NormalizedEntry::Item {
                id: 1,
                label: "Open".to_string(),
                enabled: true,
                toggle: None,
            }])
        );
        assert_eq!(
            sections.get(1),
            Some(&vec![NormalizedEntry::Item {
                id: 6,
                label: "Quit".to_string(),
                enabled: true,
                toggle: None,
            }])
        );
    }

    #[test]
    fn normalizes_submenus_toggles_and_disabled() {
        let mut child_on = item(11, "Enabled Check");
        child_on.toggle_type = ToggleType::Checkmark;
        child_on.toggle_state = ToggleState::On;

        let mut child_off = item(12, "Disabled Radio");
        child_off.enabled = false;
        child_off.toggle_type = ToggleType::Radio;
        child_off.toggle_state = ToggleState::Off;

        let sub = MenuItem {
            id: 10,
            menu_type: MenuType::Standard,
            label: Some("Options".to_string()),
            enabled: true,
            visible: true,
            children_display: Some("submenu".to_string()),
            submenu: vec![child_on, child_off],
            ..Default::default()
        };

        let sections = normalize_menu_sections(&[sub]);
        assert_eq!(
            sections,
            vec![vec![NormalizedEntry::Submenu {
                label: "Options".to_string(),
                enabled: true,
                sections: vec![vec![
                    NormalizedEntry::Item {
                        id: 11,
                        label: "Enabled Check".to_string(),
                        enabled: true,
                        toggle: Some(true),
                    },
                    NormalizedEntry::Item {
                        id: 12,
                        label: "Disabled Radio".to_string(),
                        enabled: false,
                        toggle: Some(false),
                    },
                ]],
            }]]
        );
    }
}
