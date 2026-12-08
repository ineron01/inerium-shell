use std::cell::RefCell;
use std::rc::{Rc, Weak};
use std::sync::mpsc;

use gtk4::prelude::*;
use gtk4::{Box as GtkBox, Button, GestureClick};
use inerium_i18n::Lang;

use crate::ipc;
use crate::monitors::BarWindowContext;

const DEFAULT_LAYOUT_CODE: &str = "EN";
const SWITCH_LAYOUT_CMD: &str = "switchxkblayout all next";

/// Maps a Hyprland keymap name to a two-letter uppercase layout code.
pub fn keymap_to_code(km: &str) -> String {
    let lower = km.to_ascii_lowercase();
    if lower.contains("russian") || km.contains("RU") {
        return "RU".to_string();
    }
    if lower.contains("english") || km.contains("US") || km.contains("GB") {
        return "EN".to_string();
    }
    if lower.contains("ukrainian") || km.contains("UA") {
        return "UA".to_string();
    }
    if lower.contains("german") || km.contains("DE") {
        return "DE".to_string();
    }
    if lower.contains("french") || km.contains("FR") {
        return "FR".to_string();
    }
    if lower.contains("spanish") || km.contains("ES") {
        return "ES".to_string();
    }
    if lower.contains("polish") || km.contains("PL") {
        return "PL".to_string();
    }
    let letters: String = km
        .chars()
        .filter(|c| c.is_ascii_alphabetic())
        .take(2)
        .map(|c| c.to_ascii_uppercase())
        .collect();
    if letters.len() == 2 {
        letters
    } else {
        DEFAULT_LAYOUT_CODE.to_string()
    }
}

/// Parses the payload of a Hyprland `activelayout>><device>,<keymap>` event.
pub fn parse_active_layout_event(ev: &str) -> Option<String> {
    let raw = ev.split_once(',').map_or(ev, |(_, layout)| layout).trim();
    if raw.is_empty() {
        return None;
    }
    Some(keymap_to_code(raw))
}

/// Extracts the active layout code from `hyprctl -j devices` JSON output.
pub fn parse_devices_layout(json: &serde_json::Value) -> Option<String> {
    let keyboards = json.get("keyboards")?.as_array()?;
    let mut fallback_km: Option<&str> = None;

    for kb in keyboards {
        let km = kb
            .get("active_keymap")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .unwrap_or("");
        if km.is_empty() {
            continue;
        }
        if kb.get("main").and_then(|v| v.as_bool()) == Some(true) {
            return Some(keymap_to_code(km));
        }
        if fallback_km.is_none() {
            fallback_km = Some(km);
        }
    }

    fallback_km.map(keymap_to_code)
}

/// Queries Hyprland `devices` IPC synchronously and returns the current layout code.
pub fn query_current_layout() -> Option<String> {
    let val = inerium_tools::ipc::hyprland::query_json::<serde_json::Value>("devices").ok()?;
    parse_devices_layout(&val)
}

/// Formats a plain localized tooltip for the layout button (no Pango hex colors).
pub fn format_layout_tooltip(code: &str, lang: Lang) -> String {
    let long_name = match (code, lang) {
        ("RU", Lang::En) => "Russian (RU)",
        ("RU", Lang::Ru) => "Русская (RU)",
        ("EN", _) => "English (EN)",
        ("UA", Lang::En) => "Ukrainian (UA)",
        ("UA", Lang::Ru) => "Украинская (UA)",
        ("DE", Lang::En) => "German (DE)",
        ("DE", Lang::Ru) => "Немецкая (DE)",
        ("FR", Lang::En) => "French (FR)",
        ("FR", Lang::Ru) => "Французская (FR)",
        ("ES", Lang::En) => "Spanish (ES)",
        ("ES", Lang::Ru) => "Испанская (ES)",
        ("PL", Lang::En) => "Polish (PL)",
        ("PL", Lang::Ru) => "Польская (PL)",
        (other, _) => other,
    };
    match lang {
        Lang::En => format!("Keyboard layout: {long_name}\nLMB: Switch"),
        Lang::Ru => format!("Раскладка: {long_name}\nЛКМ: Переключить"),
    }
}

struct LayoutInner {
    code: String,
    buttons: Vec<glib::WeakRef<Button>>,
    layout_tx: async_channel::Sender<String>,
    hypr_cmd_tx: mpsc::Sender<String>,
}

/// Shared keyboard layout controller fed by the `workspaces` `socket2` listener.
pub struct LayoutController {
    inner: Rc<RefCell<LayoutInner>>,
}

impl LayoutController {
    /// Creates the shared layout controller and subscribes to layout updates on the GTK main loop.
    pub fn new(
        layout_rx: async_channel::Receiver<String>,
        layout_tx: async_channel::Sender<String>,
        hypr_cmd_tx: mpsc::Sender<String>,
    ) -> Rc<Self> {
        let inner = Rc::new(RefCell::new(LayoutInner {
            code: DEFAULT_LAYOUT_CODE.to_string(),
            buttons: Vec::new(),
            layout_tx,
            hypr_cmd_tx,
        }));

        let weak_inner: Weak<RefCell<LayoutInner>> = Rc::downgrade(&inner);
        glib::spawn_future_local(async move {
            while let Ok(code) = layout_rx.recv().await {
                let Some(strong) = weak_inner.upgrade() else {
                    break;
                };
                apply_layout_code(&strong, code);
            }
        });

        Rc::new(Self { inner })
    }

    /// Attaches a layout indicator button to `container`.
    pub fn attach(&self, ctx: &BarWindowContext, container: &GtkBox, in_group: bool) {
        let (code, hypr_cmd_tx) = {
            let st = self.inner.borrow();
            (st.code.clone(), st.hypr_cmd_tx.clone())
        };

        let btn = Button::builder()
            .label(&code)
            .focusable(false)
            .css_classes([
                if in_group { "bar-item" } else { "bar-island" },
                "layout-btn",
            ])
            .build();
        btn.set_tooltip_text(Some(&format_layout_tooltip(&code, Lang::get())));

        let mod_cfg = ctx.config.modules.get("layout").cloned();
        let lmb_cmd = mod_cfg.as_ref().and_then(|c| c.on_click.clone());
        btn.connect_clicked(move |_| {
            if let Some(ref cmd) = lmb_cmd {
                ipc::spawn_shell_action(cmd);
            } else {
                let _ = hypr_cmd_tx.send(SWITCH_LAYOUT_CMD.to_string());
            }
        });

        if let Some(rmb_cmd) = mod_cfg.and_then(|c| c.on_click_right) {
            let rmb = GestureClick::builder().button(3).build();
            rmb.connect_released(move |gesture, _, _, _| {
                gesture.set_state(gtk4::EventSequenceState::Claimed);
                ipc::spawn_shell_action(&rmb_cmd);
            });
            btn.add_controller(rmb);
        }

        container.append(&btn);

        let mut st = self.inner.borrow_mut();
        st.buttons.retain(|w| w.upgrade().is_some());
        st.buttons.push(btn.downgrade());
    }

    /// Queries the current layout in a short background thread and notifies subscribers if available.
    pub fn trigger_refresh(&self) {
        let tx = self.inner.borrow().layout_tx.clone();
        std::thread::spawn(move || {
            if let Some(code) = query_current_layout() {
                let _ = tx.send_blocking(code);
            }
        });
    }

    /// Updates localized tooltips on all live layout buttons.
    pub fn refresh_locale(&self) {
        let (code, buttons) = {
            let mut st = self.inner.borrow_mut();
            st.buttons.retain(|w| w.upgrade().is_some());
            let buttons: Vec<Button> = st.buttons.iter().filter_map(|w| w.upgrade()).collect();
            (st.code.clone(), buttons)
        };
        let tooltip = format_layout_tooltip(&code, Lang::get());
        for btn in buttons {
            btn.set_tooltip_text(Some(&tooltip));
        }
    }
}

fn apply_layout_code(inner: &Rc<RefCell<LayoutInner>>, code: String) {
    let buttons: Vec<Button> = {
        let mut st = inner.borrow_mut();
        st.buttons.retain(|w| w.upgrade().is_some());
        if st.code == code {
            return;
        }
        st.code = code.clone();
        st.buttons.iter().filter_map(|w| w.upgrade()).collect()
    };

    let tooltip = format_layout_tooltip(&code, Lang::get());
    for btn in buttons {
        btn.set_label(&code);
        btn.set_tooltip_text(Some(&tooltip));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn keymap_to_code_known_fallback_and_empty() {
        assert_eq!(keymap_to_code("Russian"), "RU");
        assert_eq!(keymap_to_code("English (US)"), "EN");
        assert_eq!(keymap_to_code("English (GB)"), "EN");
        assert_eq!(keymap_to_code("Ukrainian"), "UA");
        assert_eq!(keymap_to_code("German"), "DE");
        assert_eq!(keymap_to_code("French"), "FR");
        assert_eq!(keymap_to_code("Spanish"), "ES");
        assert_eq!(keymap_to_code("Polish"), "PL");

        assert_eq!(keymap_to_code("Italian"), "IT");
        assert_eq!(keymap_to_code("jp"), "JP");
        assert_eq!(keymap_to_code(""), "EN");
        assert_eq!(keymap_to_code("12345"), "EN");
        assert_eq!(keymap_to_code("a"), "EN");
    }

    #[test]
    fn parse_active_layout_event_handles_commas_and_empty() {
        assert_eq!(
            parse_active_layout_event("at-translated,Russian"),
            Some("RU".to_string())
        );
        assert_eq!(
            parse_active_layout_event("at-translated,English (US)"),
            Some("EN".to_string())
        );
        assert_eq!(
            parse_active_layout_event("at-translated,English (US, intl., with dead keys)"),
            Some("EN".to_string())
        );
        assert_eq!(
            parse_active_layout_event("Russian"),
            Some("RU".to_string())
        );
        assert_eq!(parse_active_layout_event("at-translated,"), None);
        assert_eq!(parse_active_layout_event("at-translated,   "), None);
        assert_eq!(parse_active_layout_event(""), None);
    }

    #[test]
    fn parse_devices_layout_prefers_main_and_falls_back() {
        let with_main = json!({
            "keyboards": [
                {"name": "kbd-aux", "active_keymap": "Russian", "main": false},
                {"name": "kbd-main", "active_keymap": "English (US)", "main": true}
            ]
        });
        assert_eq!(parse_devices_layout(&with_main), Some("EN".to_string()));

        let without_main = json!({
            "keyboards": [
                {"name": "kbd-empty", "active_keymap": "", "main": true},
                {"name": "kbd-1", "active_keymap": "German", "main": false},
                {"name": "kbd-2", "active_keymap": "French"}
            ]
        });
        assert_eq!(parse_devices_layout(&without_main), Some("DE".to_string()));

        assert_eq!(parse_devices_layout(&json!({})), None);
        assert_eq!(parse_devices_layout(&json!({"keyboards": []})), None);
        assert_eq!(
            parse_devices_layout(&json!({"keyboards": [{"name": "x"}]})),
            None
        );
    }

    #[test]
    fn format_layout_tooltip_en_and_ru() {
        assert_eq!(
            format_layout_tooltip("RU", Lang::En),
            "Keyboard layout: Russian (RU)\nLMB: Switch"
        );
        assert_eq!(
            format_layout_tooltip("RU", Lang::Ru),
            "Раскладка: Русская (RU)\nЛКМ: Переключить"
        );
        assert_eq!(
            format_layout_tooltip("EN", Lang::En),
            "Keyboard layout: English (EN)\nLMB: Switch"
        );
        assert_eq!(
            format_layout_tooltip("EN", Lang::Ru),
            "Раскладка: English (EN)\nЛКМ: Переключить"
        );
        assert_eq!(
            format_layout_tooltip("IT", Lang::En),
            "Keyboard layout: IT\nLMB: Switch"
        );
        assert_eq!(
            format_layout_tooltip("IT", Lang::Ru),
            "Раскладка: IT\nЛКМ: Переключить"
        );
    }
}
