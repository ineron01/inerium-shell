#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )
)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{
    Align, ApplicationWindow, Box, Button, DropDown, FileDialog, FileFilter, Label, Orientation,
    Scale, StringList, gio, glib,
};

use crate::i18n::{Lang, tr};
use crate::model::{
    CURSOR_SIZE_PRESETS, SetupPaths, apply_cursor_settings, apply_font_settings,
    discover_cursor_themes, discover_fonts, install_cursor_pack, read_current_cursor_settings,
};
use crate::ui::StatusCallback;

struct InitialData {
    paths: SetupPaths,
    cursor_themes: Vec<String>,
    current_cursor_theme: String,
    current_cursor_size: u32,
    ui_fonts: Vec<String>,
    mono_fonts: Vec<String>,
    saved_font_ui: Option<String>,
    saved_font_mono: Option<String>,
    saved_font_size: Option<f32>,
}

fn round_font_size(val: f64) -> f32 {
    ((val.clamp(8.0, 18.0) * 2.0).round() / 2.0) as f32
}

fn build_dropdown_row(title: &str, dd: &DropDown) -> Box {
    let row = Box::new(Orientation::Horizontal, 10);
    let lbl = Label::new(Some(title));
    lbl.add_css_class("card-meta");
    lbl.set_xalign(0.0);
    lbl.set_hexpand(true);
    row.append(&lbl);

    dd.add_css_class("setup-dropdown");
    dd.set_sensitive(false);
    row.append(dd);
    row
}

fn populate_font_dropdown(
    dd: &DropDown,
    fonts: &[String],
    selected: Option<&str>,
    default_label: &str,
) -> Vec<String> {
    let mut items = Vec::with_capacity(fonts.len() + 2);
    items.push(default_label.to_string());
    items.extend(fonts.iter().cloned());

    let mut selected_idx = 0u32;
    if let Some(target) = selected {
        if let Some(pos) = items.iter().skip(1).position(|f| f == target) {
            selected_idx = (pos + 1) as u32;
        } else {
            items.push(target.to_string());
            selected_idx = (items.len() - 1) as u32;
        }
    }

    let refs: Vec<&str> = items.iter().map(String::as_str).collect();
    dd.set_model(Some(&StringList::new(&refs)));
    dd.set_selected(selected_idx);
    items
}

fn populate_cursor_theme_dropdown(
    dd: &DropDown,
    themes: &[String],
    selected: &str,
) -> Vec<String> {
    let mut items = themes.to_vec();
    let selected_idx = if let Some(pos) = items.iter().position(|t| t == selected) {
        pos as u32
    } else {
        items.push(selected.to_string());
        (items.len() - 1) as u32
    };
    let refs: Vec<&str> = items.iter().map(String::as_str).collect();
    dd.set_model(Some(&StringList::new(&refs)));
    dd.set_selected(selected_idx);
    items
}

pub fn build_cursor_fonts_card(
    win: &ApplicationWindow,
    status_cb: &StatusCallback,
    lang: Lang,
) -> Box {
    let card = Box::new(Orientation::Vertical, 12);
    card.add_css_class("setup-card");

    let title = Label::new(Some(tr(lang, "Cursors & Fonts", "Курсоры и шрифты")));
    title.add_css_class("card-title");
    title.set_xalign(0.0);
    card.append(&title);

    let desc = Label::new(Some(tr(
        lang,
        "Synchronize cursor theme and size across Hyprland, GTK, Qt, and UWSM, and override system fonts.",
        "Синхронизация темы и размера курсора для Hyprland, GTK, Qt и UWSM, а также переопределение системных шрифтов.",
    )));
    desc.add_css_class("card-meta");
    desc.set_xalign(0.0);
    desc.set_wrap(true);
    card.append(&desc);

    let generation = Rc::new(Cell::new(0u64));
    let syncing = Rc::new(Cell::new(true));
    let loaded = Rc::new(Cell::new(false));
    let cursor_busy = Rc::new(Cell::new(false));
    let fonts_busy = Rc::new(Cell::new(false));

    let paths_state: Rc<RefCell<Option<SetupPaths>>> = Rc::new(RefCell::new(None));
    let cursor_themes_state: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
    let ui_fonts_state: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
    let mono_fonts_state: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));

    // ── Subcard: Cursor ───────────────────────────────────────────────────────
    let cursor_sub = Box::new(Orientation::Vertical, 8);
    cursor_sub.add_css_class("setup-subcard");

    let cursor_hdr = Box::new(Orientation::Horizontal, 8);
    let cursor_sec = Label::new(Some(tr(lang, "Cursor", "Курсор")));
    cursor_sec.add_css_class("section-label");
    cursor_sec.set_xalign(0.0);
    cursor_sec.set_hexpand(true);
    cursor_hdr.append(&cursor_sec);

    let add_pack_btn = Button::with_label(tr(lang, "+ Add pack", "+ Добавить набор"));
    add_pack_btn.add_css_class("flat-btn");
    cursor_hdr.append(&add_pack_btn);

    let folder_btn = crate::ui::icon_button("󰉋", tr(lang, "Folder", "Папка"));
    folder_btn.add_css_class("flat-btn");
    cursor_hdr.append(&folder_btn);
    cursor_sub.append(&cursor_hdr);

    let cursor_theme_dd = DropDown::new(None::<StringList>, gtk4::Expression::NONE);
    cursor_theme_dd.set_enable_search(true);
    cursor_sub.append(&build_dropdown_row(
        tr(lang, "Theme", "Тема"),
        &cursor_theme_dd,
    ));

    let size_labels: Vec<String> = CURSOR_SIZE_PRESETS
        .iter()
        .map(|s| format!("{s} px"))
        .collect();
    let size_refs: Vec<&str> = size_labels.iter().map(String::as_str).collect();
    let cursor_size_dd = DropDown::new(Some(StringList::new(&size_refs)), gtk4::Expression::NONE);
    cursor_sub.append(&build_dropdown_row(
        tr(lang, "Size", "Размер"),
        &cursor_size_dd,
    ));

    card.append(&cursor_sub);

    // ── Subcard: Fonts ────────────────────────────────────────────────────────
    let fonts_sub = Box::new(Orientation::Vertical, 8);
    fonts_sub.add_css_class("setup-subcard");

    let fonts_sec = Label::new(Some(tr(lang, "Fonts", "Шрифты")));
    fonts_sec.add_css_class("section-label");
    fonts_sec.set_xalign(0.0);
    fonts_sub.append(&fonts_sec);

    let ui_font_dd = DropDown::new(None::<StringList>, gtk4::Expression::NONE);
    ui_font_dd.set_enable_search(true);
    fonts_sub.append(&build_dropdown_row(
        tr(lang, "Interface font (UI)", "Шрифт интерфейса (UI)"),
        &ui_font_dd,
    ));

    let mono_font_dd = DropDown::new(None::<StringList>, gtk4::Expression::NONE);
    mono_font_dd.set_enable_search(true);
    fonts_sub.append(&build_dropdown_row(
        tr(lang, "Monospace font", "Моноширинный шрифт"),
        &mono_font_dd,
    ));

    let size_row = Box::new(Orientation::Horizontal, 10);
    let font_size_lbl_title = Label::new(Some(tr(lang, "Font size", "Размер шрифта")));
    font_size_lbl_title.add_css_class("card-meta");
    font_size_lbl_title.set_xalign(0.0);
    font_size_lbl_title.set_width_chars(18);
    size_row.append(&font_size_lbl_title);

    let font_size_scale = Scale::with_range(Orientation::Horizontal, 8.0, 18.0, 0.5);
    font_size_scale.set_draw_value(false);
    font_size_scale.set_hexpand(true);
    font_size_scale.set_round_digits(1);
    font_size_scale.set_value(11.0);
    font_size_scale.set_sensitive(false);
    crate::ui::guard_scale_scroll(&font_size_scale);
    size_row.append(&font_size_scale);

    let font_size_val = Label::new(Some("11.0 pt"));
    font_size_val.add_css_class("card-title");
    font_size_val.set_width_chars(7);
    font_size_val.set_xalign(1.0);
    size_row.append(&font_size_val);
    fonts_sub.append(&size_row);

    let font_btn_row = Box::new(Orientation::Horizontal, 8);
    font_btn_row.set_halign(Align::End);
    let reset_fonts_btn = Button::with_label(tr(lang, "Reset", "Сбросить"));
    reset_fonts_btn.add_css_class("btn-secondary");
    reset_fonts_btn.set_sensitive(false);
    let apply_fonts_btn = Button::with_label(tr(lang, "Apply fonts", "Применить шрифты"));
    apply_fonts_btn.add_css_class("btn-primary");
    apply_fonts_btn.set_sensitive(false);
    font_btn_row.append(&reset_fonts_btn);
    font_btn_row.append(&apply_fonts_btn);
    fonts_sub.append(&font_btn_row);

    card.append(&fonts_sub);

    // ── WeakRefs & Destroy Guard ──────────────────────────────────────────────
    let card_weak = card.downgrade();
    let cursor_theme_dd_weak = cursor_theme_dd.downgrade();
    let cursor_size_dd_weak = cursor_size_dd.downgrade();
    let ui_font_dd_weak = ui_font_dd.downgrade();
    let mono_font_dd_weak = mono_font_dd.downgrade();
    let font_size_scale_weak = font_size_scale.downgrade();
    let font_size_val_weak = font_size_val.downgrade();
    let reset_fonts_btn_weak = reset_fonts_btn.downgrade();
    let apply_fonts_btn_weak = apply_fonts_btn.downgrade();
    let win_weak = win.downgrade();

    {
        let gen_cell = Rc::clone(&generation);
        card.connect_destroy(move |_| {
            gen_cell.set(gen_cell.get().wrapping_add(1));
        });
    }

    // ── Initial Async Load ────────────────────────────────────────────────────
    {
        let gen_cell = Rc::clone(&generation);
        let expected_gen = gen_cell.get();
        let card_w = card_weak.clone();
        let ctheme_w = cursor_theme_dd_weak.clone();
        let csize_w = cursor_size_dd_weak.clone();
        let uifont_w = ui_font_dd_weak.clone();
        let mfont_w = mono_font_dd_weak.clone();
        let fscale_w = font_size_scale_weak.clone();
        let fval_w = font_size_val_weak.clone();
        let rbtn_w = reset_fonts_btn_weak.clone();
        let abtn_w = apply_fonts_btn_weak.clone();
        let syncing_c = Rc::clone(&syncing);
        let loaded_c = Rc::clone(&loaded);
        let paths_c = Rc::clone(&paths_state);
        let cthemes_c = Rc::clone(&cursor_themes_state);
        let uifonts_c = Rc::clone(&ui_fonts_state);
        let mfonts_c = Rc::clone(&mono_fonts_state);

        glib::MainContext::default().spawn_local(async move {
            let Ok(data) = gio::spawn_blocking(move || {
                let paths = SetupPaths::from_env();
                let cursor_themes = discover_cursor_themes();
                let (current_cursor_theme, current_cursor_size) =
                    read_current_cursor_settings(&paths);
                let (ui_fonts, mono_fonts) = discover_fonts();
                let cfg = inerium_theme::load_appearance_config();
                InitialData {
                    paths,
                    cursor_themes,
                    current_cursor_theme,
                    current_cursor_size,
                    ui_fonts,
                    mono_fonts,
                    saved_font_ui: cfg.font_ui,
                    saved_font_mono: cfg.font_mono,
                    saved_font_size: cfg.font_size,
                }
            })
            .await
            else {
                return;
            };

            if card_w.upgrade().is_none() || gen_cell.get() != expected_gen {
                return;
            }

            syncing_c.set(true);

            *paths_c.borrow_mut() = Some(data.paths);

            if let Some(dd) = ctheme_w.upgrade() {
                let items = populate_cursor_theme_dropdown(
                    &dd,
                    &data.cursor_themes,
                    &data.current_cursor_theme,
                );
                *cthemes_c.borrow_mut() = items;
                dd.set_sensitive(true);
            }

            if let Some(dd) = csize_w.upgrade() {
                let idx = CURSOR_SIZE_PRESETS
                    .iter()
                    .position(|&s| s == data.current_cursor_size)
                    .unwrap_or(2);
                dd.set_selected(idx as u32);
                dd.set_sensitive(true);
            }

            let default_lbl = tr(lang, "Theme default", "По умолчанию (из темы)");
            if let Some(dd) = uifont_w.upgrade() {
                let items = populate_font_dropdown(
                    &dd,
                    &data.ui_fonts,
                    data.saved_font_ui.as_deref(),
                    default_lbl,
                );
                *uifonts_c.borrow_mut() = items;
                dd.set_sensitive(true);
            }

            if let Some(dd) = mfont_w.upgrade() {
                let items = populate_font_dropdown(
                    &dd,
                    &data.mono_fonts,
                    data.saved_font_mono.as_deref(),
                    default_lbl,
                );
                *mfonts_c.borrow_mut() = items;
                dd.set_sensitive(true);
            }

            let pt = f64::from(data.saved_font_size.unwrap_or(11.0)).clamp(8.0, 18.0);
            if let Some(sc) = fscale_w.upgrade() {
                sc.set_value(pt);
                sc.set_sensitive(true);
            }
            if let Some(lbl) = fval_w.upgrade() {
                lbl.set_text(&format!("{pt:.1} pt"));
            }
            if let Some(btn) = rbtn_w.upgrade() {
                btn.set_sensitive(true);
            }
            if let Some(btn) = abtn_w.upgrade() {
                btn.set_sensitive(true);
            }

            syncing_c.set(false);
            loaded_c.set(true);
        });
    }

    // ── Cursor Theme / Size Apply Handler ─────────────────────────────────────
    let trigger_cursor_apply = {
        let gen_cell = Rc::clone(&generation);
        let syncing_c = Rc::clone(&syncing);
        let loaded_c = Rc::clone(&loaded);
        let busy_c = Rc::clone(&cursor_busy);
        let card_w = card_weak.clone();
        let ctheme_w = cursor_theme_dd_weak.clone();
        let csize_w = cursor_size_dd_weak.clone();
        let paths_c = Rc::clone(&paths_state);
        let cthemes_c = Rc::clone(&cursor_themes_state);
        let status_c = status_cb.clone();

        Rc::new(move || {
            if syncing_c.get() || !loaded_c.get() || busy_c.get() {
                return;
            }
            let Some(paths) = paths_c.borrow().clone() else {
                return;
            };
            let theme = {
                let Some(dd) = ctheme_w.upgrade() else {
                    return;
                };
                let idx = dd.selected() as usize;
                let themes = cthemes_c.borrow();
                let Some(t) = themes.get(idx).cloned() else {
                    return;
                };
                t
            };
            let size = {
                let Some(dd) = csize_w.upgrade() else {
                    return;
                };
                let idx = dd.selected() as usize;
                CURSOR_SIZE_PRESETS.get(idx).copied().unwrap_or(24)
            };

            busy_c.set(true);
            if let Some(dd) = ctheme_w.upgrade() {
                dd.set_sensitive(false);
            }
            if let Some(dd) = csize_w.upgrade() {
                dd.set_sensitive(false);
            }

            let expected_gen = gen_cell.get();
            let gen_c = Rc::clone(&gen_cell);
            let card_w2 = card_w.clone();
            let ctheme_w2 = ctheme_w.clone();
            let csize_w2 = csize_w.clone();
            let busy_c2 = Rc::clone(&busy_c);
            let status_c2 = status_c.clone();
            let theme_lbl = theme.clone();

            glib::MainContext::default().spawn_local(async move {
                let res =
                    gio::spawn_blocking(move || apply_cursor_settings(&paths, &theme, size)).await;

                if card_w2.upgrade().is_none() || gen_c.get() != expected_gen {
                    return;
                }

                busy_c2.set(false);
                if let Some(dd) = ctheme_w2.upgrade() {
                    dd.set_sensitive(true);
                }
                if let Some(dd) = csize_w2.upgrade() {
                    dd.set_sensitive(true);
                }

                match res {
                    Ok(Ok(())) => status_c2.ok(&format!(
                        "{}: {theme_lbl} ({size} px)",
                        tr(lang, "Cursor applied", "Курсор применён")
                    )),
                    Ok(Err(e)) => status_c2.error(&e),
                    Err(e) => status_c2.error(&format!("Task failed: {e:?}")),
                }
            });
        })
    };

    {
        let apply_cb = Rc::clone(&trigger_cursor_apply);
        cursor_theme_dd.connect_selected_notify(move |_| {
            apply_cb();
        });
    }
    {
        let apply_cb = Rc::clone(&trigger_cursor_apply);
        cursor_size_dd.connect_selected_notify(move |_| {
            apply_cb();
        });
    }

    // ── Add Cursor Pack Button ────────────────────────────────────────────────
    {
        let gen_cell = Rc::clone(&generation);
        let win_w = win_weak.clone();
        let card_w = card_weak.clone();
        let ctheme_w = cursor_theme_dd_weak.clone();
        let cthemes_c = Rc::clone(&cursor_themes_state);
        let syncing_c = Rc::clone(&syncing);
        let status_c = status_cb.clone();
        let apply_cb = Rc::clone(&trigger_cursor_apply);

        add_pack_btn.connect_clicked(move |_| {
            let Some(win_up) = win_w.upgrade() else {
                return;
            };
            let filter = FileFilter::new();
            filter.set_name(Some(tr(
                lang,
                "Cursor archives (*.tar.*, *.zip)",
                "Архивы курсоров (*.tar.*, *.zip)",
            )));
            for pat in [
                "*.tar.gz", "*.tgz", "*.tar.xz", "*.txz", "*.tar.bz2", "*.tar.zst", "*.zip",
            ] {
                filter.add_pattern(pat);
            }
            let filters = gio::ListStore::new::<FileFilter>();
            filters.append(&filter);

            let dialog = FileDialog::builder()
                .title(tr(lang, "Install Cursor Pack", "Установить набор курсоров"))
                .accept_label(tr(lang, "Install", "Установить"))
                .filters(&filters)
                .modal(true)
                .build();

            let expected_gen = gen_cell.get();
            let gen_c = Rc::clone(&gen_cell);
            let card_w2 = card_w.clone();
            let ctheme_w2 = ctheme_w.clone();
            let cthemes_c2 = Rc::clone(&cthemes_c);
            let syncing_c2 = Rc::clone(&syncing_c);
            let status_c2 = status_c.clone();
            let apply_cb2 = Rc::clone(&apply_cb);

            dialog.open(Some(&win_up), gio::Cancellable::NONE, move |res| {
                let Ok(file) = res else {
                    return;
                };
                let Some(path) = file.path() else {
                    return;
                };

                let gen_c3 = Rc::clone(&gen_c);
                let card_w3 = card_w2.clone();
                let ctheme_w3 = ctheme_w2.clone();
                let cthemes_c3 = Rc::clone(&cthemes_c2);
                let syncing_c3 = Rc::clone(&syncing_c2);
                let status_c3 = status_c2.clone();
                let apply_cb3 = Rc::clone(&apply_cb2);

                glib::MainContext::default().spawn_local(async move {
                    let res = gio::spawn_blocking(move || {
                        let installed = install_cursor_pack(&path)?;
                        let all_themes = discover_cursor_themes();
                        Ok::<_, String>((installed, all_themes))
                    })
                    .await;

                    if card_w3.upgrade().is_none() || gen_c3.get() != expected_gen {
                        return;
                    }

                    match res {
                        Ok(Ok((installed, all_themes))) => {
                            if let Some(first) = installed.first().cloned() {
                                if let Some(dd) = ctheme_w3.upgrade() {
                                    syncing_c3.set(true);
                                    let items =
                                        populate_cursor_theme_dropdown(&dd, &all_themes, &first);
                                    *cthemes_c3.borrow_mut() = items;
                                    syncing_c3.set(false);
                                }
                                apply_cb3();
                                status_c3.ok(&format!(
                                    "{}: {}",
                                    tr(lang, "Installed cursor pack", "Установлен набор курсоров"),
                                    installed.join(", ")
                                ));
                            }
                        }
                        Ok(Err(e)) => status_c3.error(&e),
                        Err(e) => status_c3.error(&format!("Task failed: {e:?}")),
                    }
                });
            });
        });
    }

    // ── Open Icons Folder Button ──────────────────────────────────────────────
    {
        let status_c = status_cb.clone();
        folder_btn.connect_clicked(move |_| {
            let status_c2 = status_c.clone();
            glib::MainContext::default().spawn_local(async move {
                let res = gio::spawn_blocking(move || {
                    let dir = inerium_hw::sysfs::data_dir().join("icons");
                    std::fs::create_dir_all(&dir)
                        .map_err(|e| format!("Failed creating {}: {e}", dir.display()))?;
                    inerium_tools::desktop::open_folder(&dir)
                })
                .await;
                if let Ok(Err(e)) = res {
                    status_c2.error(&e);
                }
            });
        });
    }

    // ── Font Size Scale Handler ───────────────────────────────────────────────
    {
        let fval_w = font_size_val_weak.clone();
        font_size_scale.connect_value_changed(move |sc| {
            let rounded = round_font_size(sc.value());
            if let Some(lbl) = fval_w.upgrade() {
                lbl.set_text(&format!("{rounded:.1} pt"));
            }
        });
    }

    // ── Apply Fonts Button ────────────────────────────────────────────────────
    {
        let gen_cell = Rc::clone(&generation);
        let card_w = card_weak.clone();
        let uifont_w = ui_font_dd_weak.clone();
        let mfont_w = mono_font_dd_weak.clone();
        let fscale_w = font_size_scale_weak.clone();
        let rbtn_w = reset_fonts_btn_weak.clone();
        let abtn_w = apply_fonts_btn_weak.clone();
        let uifonts_c = Rc::clone(&ui_fonts_state);
        let mfonts_c = Rc::clone(&mono_fonts_state);
        let busy_c = Rc::clone(&fonts_busy);
        let status_c = status_cb.clone();

        apply_fonts_btn.connect_clicked(move |_| {
            if busy_c.get() {
                return;
            }
            let selected_ui = uifont_w.upgrade().and_then(|dd| {
                let idx = dd.selected() as usize;
                if idx == 0 {
                    None
                } else {
                    uifonts_c.borrow().get(idx).cloned()
                }
            });
            let selected_mono = mfont_w.upgrade().and_then(|dd| {
                let idx = dd.selected() as usize;
                if idx == 0 {
                    None
                } else {
                    mfonts_c.borrow().get(idx).cloned()
                }
            });
            let size = fscale_w
                .upgrade()
                .map(|sc| round_font_size(sc.value()))
                .unwrap_or(11.0);

            busy_c.set(true);
            if let Some(btn) = rbtn_w.upgrade() {
                btn.set_sensitive(false);
            }
            if let Some(btn) = abtn_w.upgrade() {
                btn.set_sensitive(false);
            }

            let expected_gen = gen_cell.get();
            let gen_c = Rc::clone(&gen_cell);
            let card_w2 = card_w.clone();
            let rbtn_w2 = rbtn_w.clone();
            let abtn_w2 = abtn_w.clone();
            let busy_c2 = Rc::clone(&busy_c);
            let status_c2 = status_c.clone();

            glib::MainContext::default().spawn_local(async move {
                let res = gio::spawn_blocking(move || {
                    apply_font_settings(selected_ui, selected_mono, Some(size))
                })
                .await;

                if card_w2.upgrade().is_none() || gen_c.get() != expected_gen {
                    return;
                }

                busy_c2.set(false);
                if let Some(btn) = rbtn_w2.upgrade() {
                    btn.set_sensitive(true);
                }
                if let Some(btn) = abtn_w2.upgrade() {
                    btn.set_sensitive(true);
                }

                match res {
                    Ok(Ok(())) => {
                        crate::theme::reload_theme();
                        status_c2.ok(tr(lang, "Fonts applied", "Шрифты применены"));
                    }
                    Ok(Err(e)) => status_c2.error(&e),
                    Err(e) => status_c2.error(&format!("Task failed: {e:?}")),
                }
            });
        });
    }

    // ── Reset Fonts Button ────────────────────────────────────────────────────
    {
        let gen_cell = Rc::clone(&generation);
        let card_w = card_weak.clone();
        let uifont_w = ui_font_dd_weak.clone();
        let mfont_w = mono_font_dd_weak.clone();
        let fscale_w = font_size_scale_weak.clone();
        let fval_w = font_size_val_weak.clone();
        let rbtn_w = reset_fonts_btn_weak.clone();
        let abtn_w = apply_fonts_btn_weak.clone();
        let busy_c = Rc::clone(&fonts_busy);
        let status_c = status_cb.clone();

        reset_fonts_btn.connect_clicked(move |_| {
            if busy_c.get() {
                return;
            }
            busy_c.set(true);
            if let Some(btn) = rbtn_w.upgrade() {
                btn.set_sensitive(false);
            }
            if let Some(btn) = abtn_w.upgrade() {
                btn.set_sensitive(false);
            }

            let expected_gen = gen_cell.get();
            let gen_c = Rc::clone(&gen_cell);
            let card_w2 = card_w.clone();
            let uifont_w2 = uifont_w.clone();
            let mfont_w2 = mfont_w.clone();
            let fscale_w2 = fscale_w.clone();
            let fval_w2 = fval_w.clone();
            let rbtn_w2 = rbtn_w.clone();
            let abtn_w2 = abtn_w.clone();
            let busy_c2 = Rc::clone(&busy_c);
            let status_c2 = status_c.clone();

            glib::MainContext::default().spawn_local(async move {
                let res =
                    gio::spawn_blocking(move || apply_font_settings(None, None, None)).await;

                if card_w2.upgrade().is_none() || gen_c.get() != expected_gen {
                    return;
                }

                busy_c2.set(false);
                if let Some(btn) = rbtn_w2.upgrade() {
                    btn.set_sensitive(true);
                }
                if let Some(btn) = abtn_w2.upgrade() {
                    btn.set_sensitive(true);
                }

                match res {
                    Ok(Ok(())) => {
                        if let Some(dd) = uifont_w2.upgrade() {
                            dd.set_selected(0);
                        }
                        if let Some(dd) = mfont_w2.upgrade() {
                            dd.set_selected(0);
                        }
                        if let Some(sc) = fscale_w2.upgrade() {
                            sc.set_value(11.0);
                        }
                        if let Some(lbl) = fval_w2.upgrade() {
                            lbl.set_text("11.0 pt");
                        }
                        crate::theme::reload_theme();
                        status_c2.ok(tr(
                            lang,
                            "Fonts reset to theme defaults",
                            "Шрифты сброшены на значения темы",
                        ));
                    }
                    Ok(Err(e)) => status_c2.error(&e),
                    Err(e) => status_c2.error(&format!("Task failed: {e:?}")),
                }
            });
        });
    }

    card
}
