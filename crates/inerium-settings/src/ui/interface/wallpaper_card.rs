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
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{
    Align, AlertDialog, ApplicationWindow, Box, Button, ContentFit, DropDown, FileDialog,
    FileFilter, Label, Orientation, Overlay, Picture, PolicyType, ScrolledWindow, StringList,
    glib,
};
use inerium_tools::desktop::open_folder;
use inerium_tools::desktop::wallpaper::{
    MonitorTarget, apply_wallpaper, ensure_default_wallpapers, get_active_wallpapers,
    inerium_extra_wallpapers_dir, inerium_wallpapers_dir, list_connected_monitors, scan_wallpapers,
};

use crate::i18n::{Lang, tr};
use crate::ui::StatusCallback;

#[derive(Clone)]
struct WallpaperEntry {
    path: PathBuf,
    canon: Option<PathBuf>,
    is_user: bool,
}

#[derive(Clone)]
struct ActiveWallpaper {
    raw: PathBuf,
    canon: Option<PathBuf>,
}

struct WallpaperState {
    generation: Cell<u64>,
    is_applying: Cell<bool>,
    monitors_loaded: Cell<bool>,
    monitor_targets: RefCell<Vec<Option<String>>>,
    monitor_dd: glib::WeakRef<DropDown>,
    active_map: RefCell<BTreeMap<String, ActiveWallpaper>>,
    buttons: RefCell<Vec<(WallpaperEntry, glib::WeakRef<Button>)>>,
}

struct StripLoadData {
    entries: Vec<WallpaperEntry>,
    active_map: BTreeMap<String, ActiveWallpaper>,
    monitors: Option<Vec<MonitorTarget>>,
}

pub struct WallpaperCardHandle {
    pub widget: Box,
    pub refresh: Rc<dyn Fn()>,
    pub current_monitor: Rc<dyn Fn() -> Option<String>>,
}

pub fn build_wallpaper_card(
    win: &ApplicationWindow,
    status_cb: &StatusCallback,
    lang: Lang,
) -> WallpaperCardHandle {
    let wall_card = Box::new(Orientation::Vertical, 8);
    wall_card.add_css_class("setup-card");

    let wall_head = Box::new(Orientation::Vertical, 8);
    let wall_info = Box::new(Orientation::Vertical, 2);
    wall_info.set_hexpand(true);
    let wall_title = Label::new(Some(tr(
        lang,
        "Quick wallpaper picker",
        "Быстрый выбор обоев",
    )));
    wall_title.add_css_class("card-title");
    wall_title.set_xalign(0.0);
    wall_info.append(&wall_title);

    let wall_sub = Label::new(Some(tr(
        lang,
        "Source: ~/.local/share/inerium/wallpapers (applied via inerium-wallpaper)",
        "Источник: ~/.local/share/inerium/wallpapers (применяется через inerium-wallpaper)",
    )));
    wall_sub.add_css_class("card-muted");
    wall_sub.set_xalign(0.0);
    wall_sub.set_wrap(true);
    wall_sub.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
    wall_info.append(&wall_sub);
    wall_head.append(&wall_info);

    let wall_actions = Box::new(Orientation::Horizontal, 6);
    wall_actions.set_halign(Align::Start);

    let monitor_dd = DropDown::new(
        Some(StringList::new(&[tr(lang, "All displays", "Все экраны")])),
        gtk4::Expression::NONE,
    );
    monitor_dd.add_css_class("setup-dropdown");
    monitor_dd.set_valign(Align::Center);
    monitor_dd.set_visible(false);
    monitor_dd.set_tooltip_text(Some(tr(
        lang,
        "Target display for wallpaper",
        "Целевой монитор для обоев",
    )));
    wall_actions.append(&monitor_dd);

    let open_wall_btn = crate::ui::icon_button("󰉋", tr(lang, "Folder", "Папка обоев"));
    open_wall_btn.set_tooltip_text(Some(tr(
        lang,
        "Open wallpapers directory",
        "Открыть папку с обоями",
    )));
    open_wall_btn.add_css_class("flat-btn");
    {
        let status_cb_open = status_cb.clone();
        open_wall_btn.connect_clicked(move |_| {
            let status_cb_bg = status_cb_open.clone();
            glib::MainContext::default().spawn_local(async move {
                let res = gio::spawn_blocking(move || {
                    let path = inerium_wallpapers_dir();
                    std::fs::create_dir_all(&path)
                        .map_err(|e| format!("Failed creating {}: {e}", path.display()))?;
                    open_folder(&path)
                })
                .await
                .unwrap_or_else(|e| Err(format!("Task panicked: {e:?}")));
                if let Err(e) = res {
                    status_cb_bg.error(&e);
                }
            });
        });
    }
    wall_actions.append(&open_wall_btn);

    let add_btn = Button::builder()
        .label(tr(lang, "+ Add", "+ Добавить"))
        .tooltip_text(tr(lang, "Add wallpapers from files", "Добавить свои обои из файлов"))
        .build();
    add_btn.add_css_class("flat-btn");
    wall_actions.append(&add_btn);
    wall_head.append(&wall_actions);
    wall_card.append(&wall_head);

    let wall_scroll = ScrolledWindow::builder()
        .hscrollbar_policy(PolicyType::Automatic)
        .vscrollbar_policy(PolicyType::Never)
        .overlay_scrolling(false)
        .kinetic_scrolling(true)
        .build();
    wall_scroll.set_size_request(-1, 148);

    let wall_strip = Box::new(Orientation::Horizontal, 10);

    let state = Rc::new(WallpaperState {
        generation: Cell::new(0),
        is_applying: Cell::new(false),
        monitors_loaded: Cell::new(false),
        monitor_targets: RefCell::new(vec![None]),
        monitor_dd: monitor_dd.downgrade(),
        active_map: RefCell::new(BTreeMap::new()),
        buttons: RefCell::new(Vec::new()),
    });

    {
        let state_mon = Rc::downgrade(&state);
        monitor_dd.connect_selected_notify(move |_| {
            if let Some(state_up) = state_mon.upgrade() {
                update_active_highlights(&state_up);
            }
        });
    }

    {
        let state_destroy = Rc::downgrade(&state);
        wall_card.connect_destroy(move |_| {
            if let Some(state_up) = state_destroy.upgrade() {
                state_up.generation.set(state_up.generation.get().wrapping_add(1));
                state_up.buttons.borrow_mut().clear();
            }
        });
    }

    populate_wallpaper_strip(win, &wall_strip, status_cb, lang, &state);

    let status_cb_add = status_cb.clone();
    let wall_strip_add_weak = wall_strip.downgrade();
    let win_add_weak = win.downgrade();
    let state_add = state.clone();
    add_btn.connect_clicked(move |_| {
        let Some(win_up) = win_add_weak.upgrade() else {
            return;
        };
        let filter = FileFilter::new();
        filter.set_name(Some(tr(
            lang,
            "Images (*.png, *.jpg, *.jpeg, *.webp)",
            "Изображения (*.png, *.jpg, *.jpeg, *.webp)",
        )));
        filter.add_mime_type("image/png");
        filter.add_mime_type("image/jpeg");
        filter.add_mime_type("image/webp");

        let filters = gio::ListStore::new::<FileFilter>();
        filters.append(&filter);

        let dialog = FileDialog::builder()
            .title(tr(lang, "Add Wallpapers", "Добавить обои"))
            .accept_label(tr(lang, "Add", "Добавить"))
            .filters(&filters)
            .modal(true)
            .build();

        let status_cb_dlg = status_cb_add.clone();
        let strip_weak_dlg = wall_strip_add_weak.clone();
        let win_weak_dlg = win_add_weak.clone();
        let state_dlg = state_add.clone();

        dialog.open_multiple(
            Some(&win_up),
            gio::Cancellable::NONE,
            move |res| {
                if let Ok(files) = res {
                    let mut src_paths = Vec::new();
                    let n = files.n_items();
                    for i in 0..n {
                        if let Some(item) = files.item(i)
                            && let Ok(file) = item.downcast::<gio::File>()
                            && let Some(src_path) = file.path()
                        {
                            src_paths.push(src_path);
                        }
                    }
                    if src_paths.is_empty() {
                        return;
                    }
                    let status_cb_bg = status_cb_dlg.clone();
                    let strip_bg_weak = strip_weak_dlg.clone();
                    let win_bg_weak = win_weak_dlg.clone();
                    let state_bg = state_dlg.clone();
                    glib::MainContext::default().spawn_local(async move {
                        let copied = gio::spawn_blocking(move || {
                            let dest_dir_bg = inerium_wallpapers_dir();
                            let _ = std::fs::create_dir_all(&dest_dir_bg);
                            let mut copied = 0usize;
                            for src_path in src_paths {
                                if let Some(filename) = src_path.file_name() {
                                    let target = dest_dir_bg.join(filename);
                                    let same_file = src_path == target
                                        || matches!(
                                            (src_path.canonicalize(), target.canonicalize()),
                                            (Ok(a), Ok(b)) if a == b
                                        );
                                    if !same_file && std::fs::copy(&src_path, &target).is_ok() {
                                        copied += 1;
                                    }
                                }
                            }
                            copied
                        })
                        .await
                        .unwrap_or(0);
                        if copied > 0 {
                            status_cb_bg.ok(&match lang {
                                Lang::En => format!("Added {copied} wallpaper(s)"),
                                Lang::Ru => format!("Добавлено обоев: {copied}"),
                            });
                            if let (Some(win_bg), Some(strip_bg)) =
                                (win_bg_weak.upgrade(), strip_bg_weak.upgrade())
                            {
                                populate_wallpaper_strip(
                                    &win_bg,
                                    &strip_bg,
                                    &status_cb_bg,
                                    lang,
                                    &state_bg,
                                );
                            }
                        }
                    });
                }
            },
        );
    });

    wall_scroll.set_child(Some(&wall_strip));
    wall_card.append(&wall_scroll);

    let refresh: Rc<dyn Fn()> = {
        let win_weak = win.downgrade();
        let strip_weak = wall_strip.downgrade();
        let status_cb_c = status_cb.clone();
        let state_weak = Rc::downgrade(&state);
        Rc::new(move || {
            if let (Some(win_up), Some(strip_up), Some(state_up)) = (
                win_weak.upgrade(),
                strip_weak.upgrade(),
                state_weak.upgrade(),
            ) {
                populate_wallpaper_strip(&win_up, &strip_up, &status_cb_c, lang, &state_up);
            }
        })
    };

    let current_monitor: Rc<dyn Fn() -> Option<String>> = {
        let state_weak = Rc::downgrade(&state);
        Rc::new(move || {
            state_weak
                .upgrade()
                .and_then(|state_up| current_target_monitor(&state_up))
        })
    };

    WallpaperCardHandle {
        widget: wall_card,
        refresh,
        current_monitor,
    }
}

fn current_target_monitor(state: &WallpaperState) -> Option<String> {
    let dd = state.monitor_dd.upgrade()?;
    let idx = dd.selected() as usize;
    state
        .monitor_targets
        .borrow()
        .get(idx)
        .cloned()
        .flatten()
}

fn entries_match(entry: &WallpaperEntry, active: &ActiveWallpaper) -> bool {
    entry.path == active.raw
        || matches!((&entry.canon, &active.canon), (Some(ec), Some(ac)) if ec == ac)
}

fn is_wallpaper_active(
    entry: &WallpaperEntry,
    selected_monitor: Option<&str>,
    active_map: &BTreeMap<String, ActiveWallpaper>,
) -> bool {
    match selected_monitor {
        Some(mon) => active_map
            .get(mon)
            .or_else(|| active_map.get("fallback"))
            .is_some_and(|act| entries_match(entry, act)),
        None => active_map.values().any(|act| entries_match(entry, act)),
    }
}

fn update_active_highlights(state: &WallpaperState) {
    let selected = current_target_monitor(state);
    let active_map = state.active_map.borrow();
    for (entry, btn_weak) in state.buttons.borrow().iter() {
        let Some(btn) = btn_weak.upgrade() else {
            continue;
        };
        if is_wallpaper_active(entry, selected.as_deref(), &active_map) {
            btn.add_css_class("active");
        } else {
            btn.remove_css_class("active");
        }
    }
}

fn canonicalize_active_map(raw_map: BTreeMap<String, String>) -> BTreeMap<String, ActiveWallpaper> {
    raw_map
        .into_iter()
        .map(|(k, v)| {
            let raw = PathBuf::from(v);
            let canon = raw.canonicalize().ok();
            (k, ActiveWallpaper { raw, canon })
        })
        .collect()
}

fn populate_wallpaper_strip(
    win: &ApplicationWindow,
    wall_strip: &Box,
    status_cb: &StatusCallback,
    lang: Lang,
    state: &Rc<WallpaperState>,
) {
    let my_gen = state.generation.get().wrapping_add(1);
    state.generation.set(my_gen);

    while let Some(child) = wall_strip.first_child() {
        wall_strip.remove(&child);
    }
    state.buttons.borrow_mut().clear();

    let need_monitors = !state.monitors_loaded.get();
    let win_weak = win.downgrade();
    let strip_weak = wall_strip.downgrade();
    let status_cb_c = status_cb.clone();
    let state_c = state.clone();

    glib::MainContext::default().spawn_local(async move {
        let Ok(data) = gio::spawn_blocking(move || {
            let user_dir = inerium_wallpapers_dir();
            ensure_default_wallpapers(&user_dir);
            let dirs = vec![user_dir.clone(), inerium_extra_wallpapers_dir()];
            let scanned = scan_wallpapers(&dirs);
            let user_dir_canon = user_dir.canonicalize().ok();

            let entries = scanned
                .into_iter()
                .map(|path| {
                    let canon = path.canonicalize().ok();
                    let is_user = path.parent().is_some_and(|p| {
                        p == user_dir
                            || (user_dir_canon.is_some()
                                && p.canonicalize().ok() == user_dir_canon)
                    });
                    WallpaperEntry {
                        path,
                        canon,
                        is_user,
                    }
                })
                .collect();

            let active_map = canonicalize_active_map(get_active_wallpapers());
            let monitors = if need_monitors {
                Some(list_connected_monitors())
            } else {
                None
            };

            StripLoadData {
                entries,
                active_map,
                monitors,
            }
        })
        .await
        else {
            return;
        };

        if state_c.generation.get() != my_gen {
            return;
        }
        let Some(strip_c) = strip_weak.upgrade() else {
            return;
        };

        if let Some(monitors) = data.monitors {
            state_c.monitors_loaded.set(true);
            if let Some(dd) = state_c.monitor_dd.upgrade() {
                if monitors.len() > 1 {
                    let mut labels = vec![tr(lang, "All displays", "Все экраны").to_string()];
                    let mut targets: Vec<Option<String>> = vec![None];
                    for m in monitors {
                        labels.push(m.label);
                        targets.push(Some(m.name));
                    }
                    let refs: Vec<&str> = labels.iter().map(String::as_str).collect();
                    *state_c.monitor_targets.borrow_mut() = targets;
                    dd.set_model(Some(&StringList::new(&refs)));
                    dd.set_selected(0);
                    dd.set_visible(true);
                } else {
                    *state_c.monitor_targets.borrow_mut() = vec![None];
                    dd.set_visible(false);
                }
            }
        }

        *state_c.active_map.borrow_mut() = data.active_map;

        if data.entries.is_empty() {
            let empty = Label::new(Some(tr(
                lang,
                "No images found in ~/.local/share/inerium/wallpapers",
                "Изображения не найдены в ~/.local/share/inerium/wallpapers",
            )));
            empty.add_css_class("card-muted");
            empty.set_margin_top(30);
            strip_c.append(&empty);
            return;
        }

        let mut built_buttons = Vec::with_capacity(data.entries.len());

        for entry in data.entries {
            let btn = Button::new();
            btn.add_css_class("wall-card");

            let inner = Box::new(Orientation::Vertical, 4);
            let pic = Picture::new();
            pic.set_content_fit(ContentFit::Cover);
            pic.set_can_shrink(true);
            pic.set_size_request(144, 82);
            pic.add_css_class("wall-thumb");
            inner.append(&pic);

            // Load downscaled thumbnail asynchronously to avoid blocking the GTK main thread
            let pic_weak = pic.downgrade();
            let state_weak = Rc::downgrade(&state_c);
            let wpath_thumb = entry.path.clone();
            let wpath_fallback = entry.path.clone();
            glib::MainContext::default().spawn_local(async move {
                let raw = gio::spawn_blocking(move || {
                    let pb = gtk4::gdk_pixbuf::Pixbuf::from_file_at_scale(
                        &wpath_thumb,
                        288,
                        164,
                        true,
                    )
                    .ok()?;
                    let pixels = pb.read_pixel_bytes().to_vec();
                    Some((
                        pixels,
                        pb.has_alpha(),
                        pb.bits_per_sample(),
                        pb.width(),
                        pb.height(),
                        pb.rowstride(),
                    ))
                })
                .await
                .ok()
                .flatten();

                let Some(state_up) = state_weak.upgrade() else {
                    return;
                };
                if state_up.generation.get() != my_gen {
                    return;
                }
                let Some(pic) = pic_weak.upgrade() else {
                    return;
                };

                if let Some((pixels, has_alpha, bits, w, h, rowstride)) = raw {
                    let pb = gtk4::gdk_pixbuf::Pixbuf::from_bytes(
                        &glib::Bytes::from_owned(pixels),
                        gtk4::gdk_pixbuf::Colorspace::Rgb,
                        has_alpha,
                        bits,
                        w,
                        h,
                        rowstride,
                    );
                    let tex = gdk4::Texture::for_pixbuf(&pb);
                    pic.set_paintable(Some(&tex));
                } else {
                    let file = gio::File::for_path(&wpath_fallback);
                    if let Ok(tex) = gdk4::Texture::from_file(&file) {
                        pic.set_paintable(Some(&tex));
                    } else {
                        pic.set_filename(Some(&wpath_fallback));
                    }
                }
            });

            let fname = entry
                .path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("wallpaper")
                .to_string();
            let short = truncate_label(&fname, 18);
            let lbl = Label::new(Some(&short));
            lbl.add_css_class("wall-name");
            inner.append(&lbl);

            if !entry.is_user {
                let badge = Label::new(Some("[extra]"));
                badge.add_css_class("card-meta");
                inner.append(&badge);
            }

            btn.set_child(Some(&inner));

            // Wire click to apply wallpaper
            {
                let entry_c = entry.clone();
                let fname_c = fname.clone();
                let state_click = state_c.clone();
                let status_cb_click = status_cb_c.clone();
                let strip_click_weak = strip_weak.clone();
                let win_click_weak = win_weak.clone();
                let btn_weak = btn.downgrade();

                btn.connect_clicked(move |_| {
                    if state_click.is_applying.get() {
                        return;
                    }
                    state_click.is_applying.set(true);

                    for (_, bw) in state_click.buttons.borrow().iter() {
                        if let Some(b) = bw.upgrade() {
                            b.remove_css_class("active");
                        }
                    }
                    if let Some(b) = btn_weak.upgrade() {
                        b.add_css_class("active");
                    }

                    let target_monitor = current_target_monitor(&state_click);
                    let wpath_orig = entry_c.path.clone();
                    let is_user = entry_c.is_user;
                    let fname_bg = fname_c.clone();
                    let fname_done = fname_c.clone();
                    let status_cb_done = status_cb_click.clone();
                    let state_done = state_click.clone();
                    let strip_done_weak = strip_click_weak.clone();
                    let win_done_weak = win_click_weak.clone();

                    status_cb_click.warn(tr(lang, "Applying wallpaper...", "Применение обоев..."));
                    glib::MainContext::default().spawn_local(async move {
                        let res = gio::spawn_blocking(move || {
                            let target = if is_user {
                                wpath_orig
                            } else {
                                let dest_dir = inerium_wallpapers_dir();
                                std::fs::create_dir_all(&dest_dir).map_err(|e| {
                                    format!("Failed creating {}: {e}", dest_dir.display())
                                })?;
                                let copied = dest_dir.join(&fname_bg);
                                std::fs::copy(&wpath_orig, &copied)
                                    .map_err(|e| format!("Failed copying wallpaper: {e}"))?;
                                copied
                            };
                            apply_wallpaper(&target, target_monitor.as_deref(), false)?;
                            Ok::<_, String>(canonicalize_active_map(get_active_wallpapers()))
                        })
                        .await
                        .unwrap_or_else(|e| Err(format!("Task panicked: {e:?}")));

                        state_done.is_applying.set(false);
                        match res {
                            Ok(new_active_map) => {
                                *state_done.active_map.borrow_mut() = new_active_map;
                                update_active_highlights(&state_done);
                                status_cb_done.ok(&match lang {
                                    Lang::En => format!("Wallpaper '{fname_done}' applied"),
                                    Lang::Ru => format!("Обои '{fname_done}' применены"),
                                });
                                if !is_user
                                    && let (Some(win_done), Some(strip_done)) =
                                        (win_done_weak.upgrade(), strip_done_weak.upgrade())
                                {
                                    populate_wallpaper_strip(
                                        &win_done,
                                        &strip_done,
                                        &status_cb_done,
                                        lang,
                                        &state_done,
                                    );
                                }
                            }
                            Err(e) => {
                                update_active_highlights(&state_done);
                                status_cb_done.error(&e);
                            }
                        }
                    });
                });
            }

            if entry.is_user {
                let overlay = Overlay::new();
                overlay.set_child(Some(&btn));

                let del_btn = Button::with_label("✕");
                del_btn.add_css_class("wall-delete-btn");
                del_btn.set_tooltip_text(Some(tr(
                    lang,
                    "Delete wallpaper",
                    "Удалить обои",
                )));
                del_btn.set_halign(Align::End);
                del_btn.set_valign(Align::Start);
                overlay.add_overlay(&del_btn);

                let del_path = entry.path.clone();
                let del_fname = fname.clone();
                let win_del_weak = win_weak.clone();
                let strip_del_weak = strip_weak.clone();
                let status_cb_del = status_cb_c.clone();
                let state_del = state_c.clone();

                del_btn.connect_clicked(move |_| {
                    let Some(win_del) = win_del_weak.upgrade() else {
                        return;
                    };
                    let detail = match lang {
                        Lang::En => format!("Delete '{del_fname}' from ~/.local/share/inerium/wallpapers?"),
                        Lang::Ru => format!("Удалить «{del_fname}» из ~/.local/share/inerium/wallpapers?"),
                    };
                    let dialog = AlertDialog::builder()
                        .message(tr(lang, "Delete wallpaper?", "Удалить обои?"))
                        .detail(detail)
                        .buttons([
                            tr(lang, "Cancel", "Отмена"),
                            tr(lang, "Delete", "Удалить"),
                        ])
                        .cancel_button(0)
                        .default_button(1)
                        .modal(true)
                        .build();

                    let path_bg = del_path.clone();
                    let fname_msg = del_fname.clone();
                    let win_after_weak = win_del_weak.clone();
                    let strip_after_weak = strip_del_weak.clone();
                    let status_cb_after = status_cb_del.clone();
                    let state_after = state_del.clone();

                    dialog.choose(Some(&win_del), gio::Cancellable::NONE, move |choice| {
                        if choice != Ok(1) {
                            return;
                        }
                        glib::MainContext::default().spawn_local(async move {
                            let res = gio::spawn_blocking(move || delete_user_wallpaper(&path_bg))
                                .await
                                .unwrap_or_else(|e| Err(format!("Task panicked: {e:?}")));
                            match res {
                                Ok(()) => {
                                    status_cb_after.ok(&match lang {
                                        Lang::En => format!("Wallpaper '{fname_msg}' deleted"),
                                        Lang::Ru => format!("Обои «{fname_msg}» удалены"),
                                    });
                                    if let (Some(win_after), Some(strip_after)) =
                                        (win_after_weak.upgrade(), strip_after_weak.upgrade())
                                    {
                                        populate_wallpaper_strip(
                                            &win_after,
                                            &strip_after,
                                            &status_cb_after,
                                            lang,
                                            &state_after,
                                        );
                                    }
                                }
                                Err(e) => status_cb_after.error(&e),
                            }
                        });
                    });
                });

                strip_c.append(&overlay);
            } else {
                strip_c.append(&btn);
            }

            built_buttons.push((entry, btn.downgrade()));
        }

        *state_c.buttons.borrow_mut() = built_buttons;
        update_active_highlights(&state_c);
    });
}

fn delete_user_wallpaper(path: &std::path::Path) -> Result<(), String> {
    let meta = std::fs::symlink_metadata(path)
        .map_err(|e| format!("Failed inspecting {}: {e}", path.display()))?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err("Refusing to delete non-regular file or symlink".to_string());
    }
    let user_dir = inerium_wallpapers_dir()
        .canonicalize()
        .map_err(|e| format!("Failed resolving wallpapers directory: {e}"))?;
    let canon_file = path
        .canonicalize()
        .map_err(|e| format!("Failed resolving wallpaper path: {e}"))?;
    if canon_file.parent() != Some(user_dir.as_path()) {
        return Err("Refusing to delete file outside user wallpapers directory".to_string());
    }
    std::fs::remove_file(&canon_file)
        .map_err(|e| format!("Failed deleting {}: {e}", canon_file.display()))
}

fn truncate_label(s: &str, max_chars: usize) -> String {
    let mut chars = s.chars();
    let collected: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{collected}…")
    } else {
        collected
    }
}
