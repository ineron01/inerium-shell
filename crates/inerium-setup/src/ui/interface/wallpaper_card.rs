use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{
    ApplicationWindow, Box, Button, ContentFit, FileDialog, FileFilter, Label, Orientation,
    Picture, PolicyType, ScrolledWindow, glib,
};

use crate::i18n::{Lang, tr};
use crate::model::{SetupPaths, parse_active_wallpaper, scan_wallpapers};
use crate::system::apply_wallpaper;
use crate::ui::StatusCallback;

pub fn build_wallpaper_card(
    win: &ApplicationWindow,
    paths: &SetupPaths,
    status_cb: &StatusCallback,
    lang: Lang,
) -> Box {
    let wall_card = Box::new(Orientation::Vertical, 8);
    wall_card.add_css_class("setup-card");

    let wall_head = Box::new(Orientation::Horizontal, 8);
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
    wall_info.append(&wall_sub);
    wall_head.append(&wall_info);

    let open_wall_btn = Button::builder()
        .label(tr(lang, "󰉋 Folder", "󰉋 Папка обоев"))
        .tooltip_text(tr(lang, "Open wallpapers directory", "Открыть папку с обоями"))
        .build();
    open_wall_btn.add_css_class("flat-btn");
    let paths_open = paths.clone();
    open_wall_btn.connect_clicked(move |_| {
        let path = paths_open.inerium_wallpapers_dir();
        std::thread::spawn(move || {
            let _ = std::fs::create_dir_all(&path);
            if let Ok(mut ch) = std::process::Command::new("xdg-open").arg(&path).spawn() {
                let _ = ch.wait();
            }
        });
    });
    wall_head.append(&open_wall_btn);

    let add_btn = Button::builder()
        .label(tr(lang, "+ Add", "+ Добавить"))
        .tooltip_text(tr(lang, "Add wallpapers from files", "Добавить свои обои из файлов"))
        .build();
    add_btn.add_css_class("flat-btn");
    wall_head.append(&add_btn);
    wall_card.append(&wall_head);

    let wall_scroll = ScrolledWindow::builder()
        .hscrollbar_policy(PolicyType::Automatic)
        .vscrollbar_policy(PolicyType::Never)
        .kinetic_scrolling(true)
        .build();
    wall_scroll.set_size_request(-1, 134);

    let wall_strip = Box::new(Orientation::Horizontal, 10);
    populate_wallpaper_strip(&wall_strip, paths, status_cb, lang);

    let paths_add = paths.clone();
    let status_cb_add = status_cb.clone();
    let wall_strip_add = wall_strip.clone();
    let win_add = win.clone();
    add_btn.connect_clicked(move |_| {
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

        let dest_dir = paths_add.inerium_wallpapers_dir();
        let status_cb_dlg = status_cb_add.clone();
        let strip = wall_strip_add.clone();
        let paths_dlg = paths_add.clone();

        dialog.open_multiple(
            Some(&win_add),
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
                    let dest_dir_bg = dest_dir.clone();
                    let status_cb_bg = status_cb_dlg.clone();
                    let strip_bg = strip.clone();
                    let paths_bg = paths_dlg.clone();
                    glib::MainContext::default().spawn_local(async move {
                        let copied = gio::spawn_blocking(move || {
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
                            populate_wallpaper_strip(&strip_bg, &paths_bg, &status_cb_bg, lang);
                        }
                    });
                }
            },
        );
    });

    wall_scroll.set_child(Some(&wall_strip));
    wall_card.append(&wall_scroll);
    wall_card
}

fn populate_wallpaper_strip(
    wall_strip: &Box,
    paths: &SetupPaths,
    status_cb: &StatusCallback,
    lang: Lang,
) {
    while let Some(child) = wall_strip.first_child() {
        wall_strip.remove(&child);
    }

    let wallpapers = scan_wallpapers(&paths.wallpaper_dirs());
    let active_wall = std::fs::read_to_string(paths.hyprpaper_conf_path())
        .ok()
        .and_then(|s| parse_active_wallpaper(&s));

    let wall_buttons: Rc<RefCell<Vec<(PathBuf, Button)>>> = Rc::new(RefCell::new(Vec::new()));
    let is_applying = Rc::new(Cell::new(false));
    let active_wall_rc = Rc::new(RefCell::new(active_wall.clone()));

    if wallpapers.is_empty() {
        let empty = Label::new(Some(tr(
            lang,
            "No images found in ~/.local/share/inerium/wallpapers",
            "Изображения не найдены в ~/.local/share/inerium/wallpapers",
        )));
        empty.add_css_class("card-muted");
        empty.set_margin_top(30);
        wall_strip.append(&empty);
    } else {
        for wpath in wallpapers {
            let btn = Button::new();
            btn.add_css_class("wall-card");
            if active_wall.as_ref().is_some_and(|a| a == &wpath) {
                btn.add_css_class("active");
            }

            let inner = Box::new(Orientation::Vertical, 4);
            let pic = Picture::new();
            pic.set_content_fit(ContentFit::Cover);
            pic.set_can_shrink(true);
            pic.set_size_request(144, 82);
            pic.add_css_class("wall-thumb");
            inner.append(&pic);

            // Load downscaled thumbnail asynchronously to avoid blocking the GTK main thread
            let pic_weak = pic.downgrade();
            let wpath_thumb = wpath.clone();
            let wpath_fallback = wpath.clone();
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

            let active_dir = paths.inerium_wallpapers_dir();
            let is_extra = !wpath.starts_with(&active_dir)
                || wpath.parent() != Some(&active_dir);

            let fname = wpath
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("wallpaper");
            let short = truncate_label(fname, 18);
            let lbl = Label::new(Some(&short));
            lbl.add_css_class("wall-name");
            inner.append(&lbl);

            if is_extra {
                let badge = Label::new(Some("[extra]"));
                badge.add_css_class("card-meta");
                inner.append(&badge);
            }

            btn.set_child(Some(&inner));
            wall_buttons.borrow_mut().push((wpath.clone(), btn.clone()));
            wall_strip.append(&btn);
        }
    }

    let paths_click = paths.clone();
    for (wpath, btn) in wall_buttons.borrow().iter() {
        let wpath = wpath.clone();
        let wall_buttons = wall_buttons.clone();
        let status_cb = status_cb.clone();
        let paths = paths_click.clone();
        let is_applying = is_applying.clone();
        let active_wall_rc = active_wall_rc.clone();
        let wall_strip = wall_strip.clone();
        btn.connect_clicked(move |_| {
            if is_applying.get() {
                return;
            }
            is_applying.set(true);
            let prev_active = active_wall_rc.borrow().clone();
            for (p, b) in wall_buttons.borrow().iter() {
                if p == &wpath {
                    b.add_css_class("active");
                } else {
                    b.remove_css_class("active");
                }
            }
            let wpath_orig = wpath.clone();
            let status_cb = status_cb.clone();
            let active_dir = paths.inerium_wallpapers_dir();
            let is_applying_c = is_applying.clone();
            let wall_buttons_c = wall_buttons.clone();
            let active_wall_c = active_wall_rc.clone();
            let strip_c = wall_strip.clone();
            let paths_c = paths.clone();

            status_cb.warn(tr(lang, "Applying wallpaper...", "Применение обоев..."));
            glib::MainContext::default().spawn_local(async move {
                let fname = wpath_orig
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("wallpaper")
                    .to_string();
                let is_extra = !wpath_orig.starts_with(&active_dir)
                    || wpath_orig.parent() != Some(&active_dir);

                let fname_bg = fname.clone();
                let res = gio::spawn_blocking(move || {
                    let wpath_bg = if is_extra {
                        std::fs::create_dir_all(&active_dir)
                            .map_err(|e| format!("Failed creating {}: {e}", active_dir.display()))?;
                        let target = active_dir.join(&fname_bg);
                        std::fs::copy(&wpath_orig, &target)
                            .map_err(|e| format!("Failed copying wallpaper: {e}"))?;
                        target
                    } else {
                        wpath_orig
                    };
                    apply_wallpaper(&wpath_bg).map(|()| wpath_bg)
                })
                .await
                .unwrap_or_else(|e| Err(format!("Task panicked: {e:?}")));

                is_applying_c.set(false);
                match res {
                    Ok(applied_path) => {
                        *active_wall_c.borrow_mut() = Some(applied_path);
                        status_cb.ok(&match lang {
                            Lang::En => format!("Wallpaper '{fname}' applied"),
                            Lang::Ru => format!("Обои '{fname}' применены"),
                        });
                        if is_extra {
                            populate_wallpaper_strip(&strip_c, &paths_c, &status_cb, lang);
                        }
                    }
                    Err(e) => {
                        for (p, b) in wall_buttons_c.borrow().iter() {
                            if prev_active.as_ref().is_some_and(|a| a == p) {
                                b.add_css_class("active");
                            } else {
                                b.remove_css_class("active");
                            }
                        }
                        status_cb.error(&e);
                    }
                }
            });
        });
    }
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
