#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )
)]

use std::cell::RefCell;
use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{
    Align, Box, Button, Entry, FlowBox, Label, Orientation, SelectionMode, gio, glib,
};
use inerium_theme::{Palette, Rgba, ThemeConfig};

use crate::i18n::{Lang, tr};
use crate::ui::StatusCallback;
use crate::ui::color_picker::{IneriumColorPicker, WeakColorPicker, extract_palette_presets, format_hex};

/// Replaces the RGB channels of an existing color string while preserving its alpha channel.
pub fn replace_rgb_preserving_alpha(existing: &str, rgb: (u8, u8, u8)) -> String {
    let prev = Rgba::parse(existing);
    Rgba(rgb.0, rgb.1, rgb.2, prev.3).to_css_rgba()
}

/// Editable palette color fields exposed in Theme Studio.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StudioColorField {
    BgCanvas,
    BgSurface,
    BgSurfaceHover,
    BgSurfaceActive,
    TextHeading,
    TextPrimary,
    TextMuted,
    BorderSubtle,
    BorderActive,
    BorderActiveSecondary,
    AccentPrimary,
    AccentGreen,
    AccentBlue,
    AccentAmber,
    AccentRed,
    AccentAqua,
    AccentPurple,
}

impl StudioColorField {
    fn label(self, lang: Lang) -> &'static str {
        match self {
            Self::BgCanvas => tr(lang, "Canvas", "Фон окна"),
            Self::BgSurface => tr(lang, "Surface", "Карточки"),
            Self::BgSurfaceHover => tr(lang, "Hover", "Наведение"),
            Self::BgSurfaceActive => tr(lang, "Active", "Активный"),
            Self::TextHeading => tr(lang, "Heading", "Заголовки"),
            Self::TextPrimary => tr(lang, "Primary text", "Основной текст"),
            Self::TextMuted => tr(lang, "Muted text", "Приглушённый"),
            Self::BorderSubtle => tr(lang, "Subtle border", "Рамка"),
            Self::BorderActive => tr(lang, "Active border", "Активная рамка"),
            Self::BorderActiveSecondary => tr(lang, "Secondary border", "Вторая рамка"),
            Self::AccentPrimary => tr(lang, "Primary", "Основной"),
            Self::AccentGreen => tr(lang, "Green", "Зелёный"),
            Self::AccentBlue => tr(lang, "Blue", "Синий"),
            Self::AccentAmber => tr(lang, "Amber", "Янтарный"),
            Self::AccentRed => tr(lang, "Red", "Красный"),
            Self::AccentAqua => tr(lang, "Aqua", "Бирюзовый"),
            Self::AccentPurple => tr(lang, "Purple", "Фиолетовый"),
        }
    }

    fn is_accent_override_sensitive(self) -> bool {
        matches!(
            self,
            Self::AccentPrimary | Self::BorderActive | Self::BorderActiveSecondary
        )
    }
}

/// Reads an RGB tuple for a palette field, resolving optional fields via Palette fallback getters.
pub fn read_field_rgb(palette: &Palette, field: StudioColorField) -> (u8, u8, u8) {
    let rgba = match field {
        StudioColorField::BgCanvas => Rgba::parse(&palette.bg_canvas),
        StudioColorField::BgSurface => Rgba::parse(&palette.bg_surface),
        StudioColorField::BgSurfaceHover => Rgba::parse(&palette.get_surface_hover()),
        StudioColorField::BgSurfaceActive => Rgba::parse(&palette.get_surface_active()),
        StudioColorField::TextHeading => Rgba::parse(&palette.text_heading),
        StudioColorField::TextPrimary => Rgba::parse(&palette.text_primary),
        StudioColorField::TextMuted => Rgba::parse(&palette.get_text_muted()),
        StudioColorField::BorderSubtle => Rgba::parse(&palette.border_subtle),
        StudioColorField::BorderActive => Rgba::parse(&palette.border_active),
        StudioColorField::BorderActiveSecondary => {
            Rgba::parse(palette.get_border_active_secondary())
        }
        StudioColorField::AccentPrimary => Rgba::parse(palette.get_primary()),
        StudioColorField::AccentGreen => Rgba::parse(&palette.accent_green),
        StudioColorField::AccentBlue => Rgba::parse(&palette.accent_blue),
        StudioColorField::AccentAmber => Rgba::parse(&palette.accent_amber),
        StudioColorField::AccentRed => Rgba::parse(&palette.accent_red),
        StudioColorField::AccentAqua => Rgba::parse(&palette.accent_aqua),
        StudioColorField::AccentPurple => Rgba::parse(&palette.accent_purple),
    };
    (rgba.0, rgba.1, rgba.2)
}

/// Applies an RGB update to a palette field, preserving alpha where appropriate and clearing derived overrides.
pub fn apply_field_rgb(palette: &mut Palette, field: StudioColorField, rgb: (u8, u8, u8)) {
    match field {
        StudioColorField::BgCanvas => {
            palette.bg_canvas = replace_rgb_preserving_alpha(&palette.bg_canvas, rgb);
        }
        StudioColorField::BgSurface => {
            palette.bg_surface = format_hex(rgb);
        }
        StudioColorField::BgSurfaceHover => {
            palette.bg_surface_hover = Some(format_hex(rgb));
        }
        StudioColorField::BgSurfaceActive => {
            palette.bg_surface_active = Some(format_hex(rgb));
        }
        StudioColorField::TextHeading => {
            palette.text_heading = format_hex(rgb);
        }
        StudioColorField::TextPrimary => {
            palette.text_primary = format_hex(rgb);
        }
        StudioColorField::TextMuted => {
            palette.text_muted = Some(format_hex(rgb));
        }
        StudioColorField::BorderSubtle => {
            palette.border_subtle = replace_rgb_preserving_alpha(&palette.border_subtle, rgb);
        }
        StudioColorField::BorderActive => {
            palette.border_active = format_hex(rgb);
        }
        StudioColorField::BorderActiveSecondary => {
            palette.border_active_secondary = Some(format_hex(rgb));
        }
        StudioColorField::AccentPrimary => {
            palette.accent_primary = Some(format_hex(rgb));
            palette.slider_fill = None;
        }
        StudioColorField::AccentGreen => {
            palette.accent_green = format_hex(rgb);
            palette.accent_green_bg = None;
            palette.accent_green_border = None;
        }
        StudioColorField::AccentBlue => {
            palette.accent_blue = format_hex(rgb);
            palette.accent_blue_bg = None;
            palette.accent_blue_border = None;
        }
        StudioColorField::AccentAmber => {
            palette.accent_amber = format_hex(rgb);
            palette.accent_amber_bg = None;
            palette.accent_amber_border = None;
        }
        StudioColorField::AccentRed => {
            palette.accent_red = format_hex(rgb);
            palette.accent_red_bg = None;
            palette.accent_red_border = None;
        }
        StudioColorField::AccentAqua => {
            palette.accent_aqua = format_hex(rgb);
            palette.accent_aqua_bg = None;
            palette.accent_aqua_border = None;
        }
        StudioColorField::AccentPurple => {
            palette.accent_purple = format_hex(rgb);
            palette.accent_purple_bg = None;
            palette.accent_purple_border = None;
        }
    }
}

/// Normalizes and validates a new theme ID (`trim`, `lowercase`, spaces -> `-`).
pub fn normalize_new_theme_id(raw: &str) -> Result<String, String> {
    let clean = raw.trim().to_ascii_lowercase().replace(' ', "-");
    if !inerium_theme::loader::is_valid_theme_id(&clean) {
        return Err(format!(
            "Invalid theme ID '{}': use letters, digits, '-' or '_'",
            raw.trim()
        ));
    }
    Ok(clean)
}

fn title_case_from_id(id: &str) -> String {
    id.split(['-', '_'])
        .filter(|part| !part.is_empty())
        .map(|word| {
            let mut chars = word.chars();
            match chars.next() {
                Some(first) => {
                    let mut s = first.to_ascii_uppercase().to_string();
                    s.push_str(chars.as_str());
                    s
                }
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Clones a base theme under a new validated ID with Title Case name and `"User"` author.
pub fn build_cloned_theme(base: &ThemeConfig, raw_id: &str) -> Result<ThemeConfig, String> {
    let clean_id = normalize_new_theme_id(raw_id)?;
    let title_name = title_case_from_id(&clean_id);
    let mut cloned = base.clone();
    cloned.theme.id = clean_id;
    cloned.theme.name = if title_name.is_empty() {
        cloned.theme.id.clone()
    } else {
        title_name
    };
    cloned.theme.author = "User".to_string();
    cloned.theme.upstream = None;
    Ok(cloned)
}

type ThemeWithPresets = (ThemeConfig, Vec<(u8, u8, u8)>);

struct StudioState {
    theme: Option<ThemeConfig>,
    dirty: bool,
    accent_edited: bool,
    is_busy: bool,
    syncing: bool,
}

fn load_current_theme_and_presets() -> (ThemeConfig, Vec<(u8, u8, u8)>) {
    let id = inerium_theme::get_current_theme_id();
    let cfg = inerium_theme::load_theme_by_id(&id)
        .unwrap_or_else(|_| inerium_theme::get_fallback_theme(inerium_theme::is_dark_theme()));
    let presets = extract_palette_presets(&cfg.palette);
    (cfg, presets)
}

fn clear_theme_accent_override(theme_id: &str) -> Result<(), String> {
    let mut app_cfg = inerium_theme::load_appearance_config();
    let removed_accent = app_cfg.accent_overrides.remove(theme_id).is_some();
    let removed_secondary = app_cfg.border_secondary_overrides.remove(theme_id).is_some();
    if removed_accent || removed_secondary {
        inerium_theme::save_appearance_config(&app_cfg)?;
    }
    Ok(())
}

fn set_action_buttons_sensitive(
    apply_w: &glib::WeakRef<Button>,
    save_new_w: &glib::WeakRef<Button>,
    revert_w: &glib::WeakRef<Button>,
    sensitive: bool,
) {
    if let Some(b) = apply_w.upgrade() {
        b.set_sensitive(sensitive);
    }
    if let Some(b) = save_new_w.upgrade() {
        b.set_sensitive(sensitive);
    }
    if let Some(b) = revert_w.upgrade() {
        b.set_sensitive(sensitive);
    }
}

fn sync_pickers_from_theme(
    state: &Rc<RefCell<StudioState>>,
    pickers: &[(StudioColorField, WeakColorPicker)],
    theme: &ThemeConfig,
    presets: &[(u8, u8, u8)],
) {
    {
        let mut st = state.borrow_mut();
        st.theme = Some(theme.clone());
        st.dirty = false;
        st.accent_edited = false;
        st.syncing = true;
    }
    for (field, weak_picker) in pickers {
        if let Some(picker) = weak_picker.upgrade() {
            picker.set_rgb(read_field_rgb(&theme.palette, *field));
            picker.set_presets(presets);
            picker.set_sensitive(true);
        }
    }
    {
        state.borrow_mut().syncing = false;
    }
}

fn build_group_subcard(
    title: &str,
    fields: &[StudioColorField],
    state: &Rc<RefCell<StudioState>>,
    pickers_out: &mut Vec<(StudioColorField, WeakColorPicker)>,
    lang: Lang,
) -> Box {
    let sub = Box::new(Orientation::Vertical, 8);
    sub.add_css_class("setup-subcard");

    let lbl = Label::new(Some(title));
    lbl.add_css_class("section-label");
    lbl.set_xalign(0.0);
    sub.append(&lbl);

    let flow = FlowBox::new();
    flow.set_selection_mode(SelectionMode::None);
    flow.set_min_children_per_line(1);
    flow.set_max_children_per_line(4);
    flow.set_row_spacing(6);
    flow.set_column_spacing(10);
    flow.set_homogeneous(true);

    for &field in fields {
        let cell = Box::new(Orientation::Horizontal, 8);
        cell.set_valign(Align::Center);

        let picker = IneriumColorPicker::new_manual_presets((0x20, 0x20, 0x28));
        picker.set_sensitive(false);
        cell.append(picker.widget());

        let field_lbl = Label::new(Some(field.label(lang)));
        field_lbl.add_css_class("card-meta");
        field_lbl.set_xalign(0.0);
        field_lbl.set_hexpand(true);
        field_lbl.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        cell.append(&field_lbl);

        let state_c = Rc::clone(state);
        picker.connect_changed(move |rgb| {
            let mut st = state_c.borrow_mut();
            if st.syncing {
                return;
            }
            let Some(ref mut theme) = st.theme else {
                return;
            };
            apply_field_rgb(&mut theme.palette, field, rgb);
            st.dirty = true;
            if field.is_accent_override_sensitive() {
                st.accent_edited = true;
            }
        });

        pickers_out.push((field, picker.downgrade()));
        flow.append(&cell);
    }

    sub.append(&flow);
    sub
}

/// Builds the visual Palette Studio editor for customizing and cloning themes.
pub fn build_theme_studio(
    status_cb: &StatusCallback,
    lang: Lang,
    on_themes_changed: Rc<dyn Fn()>,
) -> Box {
    let root = Box::new(Orientation::Vertical, 10);
    root.set_margin_top(6);

    let state = Rc::new(RefCell::new(StudioState {
        theme: None,
        dirty: false,
        accent_edited: false,
        is_busy: false,
        syncing: false,
    }));

    let mut pickers_list: Vec<(StudioColorField, WeakColorPicker)> = Vec::with_capacity(17);

    let surfaces_card = build_group_subcard(
        tr(lang, "Surfaces", "Поверхности"),
        &[
            StudioColorField::BgCanvas,
            StudioColorField::BgSurface,
            StudioColorField::BgSurfaceHover,
            StudioColorField::BgSurfaceActive,
        ],
        &state,
        &mut pickers_list,
        lang,
    );
    root.append(&surfaces_card);

    let text_borders_card = build_group_subcard(
        tr(lang, "Text & Borders", "Текст и рамки"),
        &[
            StudioColorField::TextHeading,
            StudioColorField::TextPrimary,
            StudioColorField::TextMuted,
            StudioColorField::BorderSubtle,
            StudioColorField::BorderActive,
            StudioColorField::BorderActiveSecondary,
        ],
        &state,
        &mut pickers_list,
        lang,
    );
    root.append(&text_borders_card);

    let accents_card = build_group_subcard(
        tr(lang, "Accents", "Акценты"),
        &[
            StudioColorField::AccentPrimary,
            StudioColorField::AccentGreen,
            StudioColorField::AccentBlue,
            StudioColorField::AccentAmber,
            StudioColorField::AccentRed,
            StudioColorField::AccentAqua,
            StudioColorField::AccentPurple,
        ],
        &state,
        &mut pickers_list,
        lang,
    );
    root.append(&accents_card);

    let pickers = Rc::new(pickers_list);

    // Bottom action bars (clone row + actions row)
    let revert_btn = Button::with_label(tr(lang, "Revert", "Сбросить"));
    revert_btn.add_css_class("flat-btn");
    revert_btn.set_sensitive(false);

    let new_id_entry = Entry::builder()
        .placeholder_text("my-theme")
        .width_chars(10)
        .hexpand(true)
        .sensitive(false)
        .build();
    new_id_entry.add_css_class("setup-entry");

    let save_new_btn = Button::with_label(tr(lang, "Save as new", "Сохранить как новую"));
    save_new_btn.add_css_class("btn-secondary");
    save_new_btn.set_sensitive(false);

    let apply_btn = Button::with_label(tr(lang, "Apply", "Применить"));
    apply_btn.add_css_class("btn-primary");
    apply_btn.set_sensitive(false);

    let clone_row = Box::new(Orientation::Horizontal, 8);
    clone_row.set_valign(Align::Center);
    clone_row.append(&new_id_entry);
    clone_row.append(&save_new_btn);
    root.append(&clone_row);

    let actions_row = Box::new(Orientation::Horizontal, 8);
    actions_row.set_valign(Align::Center);
    let spacer = Box::new(Orientation::Horizontal, 0);
    spacer.set_hexpand(true);
    actions_row.append(&revert_btn);
    actions_row.append(&spacer);
    actions_row.append(&apply_btn);
    root.append(&actions_row);

    // Initial async load
    {
        let root_w = root.downgrade();
        let state_c = Rc::clone(&state);
        let pickers_c = Rc::clone(&pickers);
        let apply_w = apply_btn.downgrade();
        let save_new_w = save_new_btn.downgrade();
        let revert_w = revert_btn.downgrade();
        let entry_w = new_id_entry.downgrade();
        glib::MainContext::default().spawn_local(async move {
            let Ok((cfg, presets)) = gio::spawn_blocking(load_current_theme_and_presets).await
            else {
                return;
            };
            if root_w.upgrade().is_none() {
                return;
            }
            sync_pickers_from_theme(&state_c, &pickers_c, &cfg, &presets);
            set_action_buttons_sensitive(&apply_w, &save_new_w, &revert_w, true);
            if let Some(entry) = entry_w.upgrade() {
                entry.set_sensitive(true);
            }
        });
    }

    // Theme change listener (skip overwrite when user has unsaved edits)
    {
        let root_w = root.downgrade();
        let state_c = Rc::clone(&state);
        let pickers_c = Rc::clone(&pickers);
        crate::theme::add_theme_listener(move || {
            if root_w.upgrade().is_none() {
                return false;
            }
            let should_reload = {
                let st = state_c.borrow();
                !st.dirty && !st.is_busy
            };
            if !should_reload {
                return true;
            }
            let root_inner = root_w.clone();
            let state_inner = Rc::clone(&state_c);
            let pickers_inner = Rc::clone(&pickers_c);
            glib::MainContext::default().spawn_local(async move {
                let Ok((cfg, presets)) = gio::spawn_blocking(load_current_theme_and_presets).await
                else {
                    return;
                };
                if root_inner.upgrade().is_none() {
                    return;
                }
                let still_clean = {
                    let st = state_inner.borrow();
                    !st.dirty && !st.is_busy
                };
                if still_clean {
                    sync_pickers_from_theme(&state_inner, &pickers_inner, &cfg, &presets);
                }
            });
            true
        });
    }

    // Apply button
    {
        let root_w = root.downgrade();
        let state_c = Rc::clone(&state);
        let apply_w = apply_btn.downgrade();
        let save_new_w = save_new_btn.downgrade();
        let revert_w = revert_btn.downgrade();
        let status_c = status_cb.clone();
        apply_btn.connect_clicked(move |_| {
            let (cfg_snapshot, accent_edited) = {
                let mut st = state_c.borrow_mut();
                if st.is_busy {
                    return;
                }
                let Some(cfg) = st.theme.clone() else {
                    return;
                };
                st.is_busy = true;
                (cfg, st.accent_edited)
            };

            set_action_buttons_sensitive(&apply_w, &save_new_w, &revert_w, false);

            let root_inner = root_w.clone();
            let state_inner = Rc::clone(&state_c);
            let apply_inner = apply_w.clone();
            let save_new_inner = save_new_w.clone();
            let revert_inner = revert_w.clone();
            let status_inner = status_c.clone();
            let hold = gio::Application::default().map(|a| a.hold());

            glib::MainContext::default().spawn_local(async move {
                let _hold = hold;
                let res = gio::spawn_blocking(move || -> Result<(), String> {
                    let themes_dir = inerium_theme::get_user_themes_dir();
                    std::fs::create_dir_all(&themes_dir)
                        .map_err(|e| format!("Failed to create themes dir: {e}"))?;
                    let path = themes_dir.join(format!("{}.toml", cfg_snapshot.theme.id));
                    if path.is_symlink() {
                        return Err(tr(
                            lang,
                            "Theme file is a symlink — use 'Save as new'",
                            "Файл темы является симлинком — используйте «Сохранить как новую»",
                        )
                        .to_string());
                    }
                    inerium_theme::save_theme_toml_to(&path, &cfg_snapshot)?;
                    if accent_edited {
                        clear_theme_accent_override(&cfg_snapshot.theme.id)?;
                    }
                    inerium_theme::apply_theme(&cfg_snapshot);
                    Ok(())
                })
                .await;

                if root_inner.upgrade().is_none() {
                    return;
                }
                {
                    state_inner.borrow_mut().is_busy = false;
                }
                set_action_buttons_sensitive(&apply_inner, &save_new_inner, &revert_inner, true);

                match res {
                    Ok(Ok(())) => {
                        {
                            let mut st = state_inner.borrow_mut();
                            st.dirty = false;
                            st.accent_edited = false;
                        }
                        crate::theme::reload_theme();
                        status_inner.ok(tr(lang, "Theme palette applied", "Палитра темы применена"));
                    }
                    Ok(Err(e)) => status_inner.error(&e),
                    Err(e) => status_inner.error(&format!("Task error: {e:?}")),
                }
            });
        });
    }

    // Save as new button
    {
        let root_w = root.downgrade();
        let state_c = Rc::clone(&state);
        let pickers_c = Rc::clone(&pickers);
        let entry_w = new_id_entry.downgrade();
        let apply_w = apply_btn.downgrade();
        let save_new_w = save_new_btn.downgrade();
        let revert_w = revert_btn.downgrade();
        let status_c = status_cb.clone();
        let on_themes_changed_c = Rc::clone(&on_themes_changed);

        save_new_btn.connect_clicked(move |_| {
            let raw_id = entry_w
                .upgrade()
                .map(|e| e.text().to_string())
                .unwrap_or_default();

            let (base_cfg, accent_edited) = {
                let st = state_c.borrow();
                if st.is_busy {
                    return;
                }
                let Some(base) = st.theme.clone() else {
                    return;
                };
                (base, st.accent_edited)
            };

            let new_cfg = match build_cloned_theme(&base_cfg, &raw_id) {
                Ok(c) => c,
                Err(e) => {
                    status_c.error(&e);
                    return;
                }
            };

            {
                state_c.borrow_mut().is_busy = true;
            }
            set_action_buttons_sensitive(&apply_w, &save_new_w, &revert_w, false);

            let root_inner = root_w.clone();
            let state_inner = Rc::clone(&state_c);
            let pickers_inner = Rc::clone(&pickers_c);
            let entry_inner = entry_w.clone();
            let apply_inner = apply_w.clone();
            let save_new_inner = save_new_w.clone();
            let revert_inner = revert_w.clone();
            let status_inner = status_c.clone();
            let on_changed_inner = Rc::clone(&on_themes_changed_c);
            let hold = gio::Application::default().map(|a| a.hold());

            glib::MainContext::default().spawn_local(async move {
                let _hold = hold;
                let res = gio::spawn_blocking(move || -> Result<ThemeWithPresets, String> {
                    let themes_dir = inerium_theme::get_user_themes_dir();
                    std::fs::create_dir_all(&themes_dir)
                        .map_err(|e| format!("Failed to create themes dir: {e}"))?;
                    let path = themes_dir.join(format!("{}.toml", new_cfg.theme.id));
                    if path.exists() || path.is_symlink() {
                        return Err(match lang {
                            Lang::En => format!("Theme '{}' already exists", new_cfg.theme.id),
                            Lang::Ru => format!("Тема '{}' уже существует", new_cfg.theme.id),
                        });
                    }
                    inerium_theme::save_theme_toml_to(&path, &new_cfg)?;
                    if accent_edited {
                        clear_theme_accent_override(&new_cfg.theme.id)?;
                    }
                    inerium_theme::apply_theme(&new_cfg);
                    let presets = extract_palette_presets(&new_cfg.palette);
                    Ok((new_cfg, presets))
                })
                .await;

                if root_inner.upgrade().is_none() {
                    return;
                }
                {
                    state_inner.borrow_mut().is_busy = false;
                }
                set_action_buttons_sensitive(&apply_inner, &save_new_inner, &revert_inner, true);

                match res {
                    Ok(Ok((saved_cfg, presets))) => {
                        let saved_id = saved_cfg.theme.id.clone();
                        sync_pickers_from_theme(&state_inner, &pickers_inner, &saved_cfg, &presets);
                        if let Some(entry) = entry_inner.upgrade() {
                            entry.set_text("");
                        }
                        crate::theme::reload_theme();
                        on_changed_inner();
                        status_inner.ok(&match lang {
                            Lang::En => format!("Theme '{saved_id}' saved & applied"),
                            Lang::Ru => format!("Тема '{saved_id}' сохранена и применена"),
                        });
                    }
                    Ok(Err(e)) => status_inner.error(&e),
                    Err(e) => status_inner.error(&format!("Task error: {e:?}")),
                }
            });
        });
    }

    // Revert button
    {
        let root_w = root.downgrade();
        let state_c = Rc::clone(&state);
        let pickers_c = Rc::clone(&pickers);
        let apply_w = apply_btn.downgrade();
        let save_new_w = save_new_btn.downgrade();
        let revert_w = revert_btn.downgrade();
        let status_c = status_cb.clone();

        revert_btn.connect_clicked(move |_| {
            {
                let mut st = state_c.borrow_mut();
                if st.is_busy {
                    return;
                }
                st.is_busy = true;
            }
            set_action_buttons_sensitive(&apply_w, &save_new_w, &revert_w, false);

            let root_inner = root_w.clone();
            let state_inner = Rc::clone(&state_c);
            let pickers_inner = Rc::clone(&pickers_c);
            let apply_inner = apply_w.clone();
            let save_new_inner = save_new_w.clone();
            let revert_inner = revert_w.clone();
            let status_inner = status_c.clone();

            glib::MainContext::default().spawn_local(async move {
                let res = gio::spawn_blocking(load_current_theme_and_presets).await;

                if root_inner.upgrade().is_none() {
                    return;
                }
                {
                    state_inner.borrow_mut().is_busy = false;
                }
                set_action_buttons_sensitive(&apply_inner, &save_new_inner, &revert_inner, true);

                if let Ok((cfg, presets)) = res {
                    sync_pickers_from_theme(&state_inner, &pickers_inner, &cfg, &presets);
                    status_inner.ok(tr(lang, "Palette edits reverted", "Изменения палитры сброшены"));
                }
            });
        });
    }

    root
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replace_rgb_preserving_alpha_keeps_opacity() {
        let updated = replace_rgb_preserving_alpha("rgba(10, 20, 30, 0.98)", (100, 150, 200));
        assert_eq!(updated, "rgba(100, 150, 200, 0.98)");

        let subtle = replace_rgb_preserving_alpha("rgba(255, 255, 255, 0.12)", (0, 128, 255));
        assert_eq!(subtle, "rgba(0, 128, 255, 0.12)");

        let opaque = replace_rgb_preserving_alpha("#112233", (0xaa, 0xbb, 0xcc));
        assert_eq!(opaque, "#aabbcc");
    }

    #[test]
    fn read_and_apply_field_rgb_updates_and_resets_derived() {
        let mut theme = inerium_theme::get_fallback_theme(true);
        theme.palette.slider_fill = Some("#111111".to_string());
        theme.palette.accent_blue_bg = Some("rgba(1, 2, 3, 0.16)".to_string());
        theme.palette.accent_blue_border = Some("rgba(1, 2, 3, 0.35)".to_string());

        apply_field_rgb(&mut theme.palette, StudioColorField::AccentPrimary, (0x12, 0x34, 0x56));
        assert_eq!(theme.palette.accent_primary.as_deref(), Some("#123456"));
        assert!(theme.palette.slider_fill.is_none());
        assert_eq!(
            read_field_rgb(&theme.palette, StudioColorField::AccentPrimary),
            (0x12, 0x34, 0x56)
        );

        apply_field_rgb(&mut theme.palette, StudioColorField::AccentBlue, (0x25, 0x63, 0xeb));
        assert_eq!(theme.palette.accent_blue, "#2563eb");
        assert!(theme.palette.accent_blue_bg.is_none());
        assert!(theme.palette.accent_blue_border.is_none());
        assert_eq!(
            read_field_rgb(&theme.palette, StudioColorField::AccentBlue),
            (0x25, 0x63, 0xeb)
        );

        apply_field_rgb(
            &mut theme.palette,
            StudioColorField::BorderActiveSecondary,
            (0xaa, 0xbb, 0xcc),
        );
        assert_eq!(
            theme.palette.border_active_secondary.as_deref(),
            Some("#aabbcc")
        );
        assert_eq!(
            read_field_rgb(&theme.palette, StudioColorField::BorderActiveSecondary),
            (0xaa, 0xbb, 0xcc)
        );
    }

    #[test]
    fn normalize_and_build_cloned_theme() {
        assert_eq!(
            normalize_new_theme_id("  My Cool_Theme ").as_deref(),
            Ok("my-cool_theme")
        );
        assert!(normalize_new_theme_id("../escape").is_err());
        assert!(normalize_new_theme_id("   ").is_err());

        let mut base = inerium_theme::get_fallback_theme(true);
        base.theme.upstream = Some("https://example.com".to_string());

        let cloned = build_cloned_theme(&base, "  kanagawa sunset ").expect("valid clone");
        assert_eq!(cloned.theme.id, "kanagawa-sunset");
        assert_eq!(cloned.theme.name, "Kanagawa Sunset");
        assert_eq!(cloned.theme.author, "User");
        assert!(cloned.theme.upstream.is_none());
    }
}
