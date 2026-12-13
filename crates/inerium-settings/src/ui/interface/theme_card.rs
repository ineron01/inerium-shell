use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{Box, Button, Label, Orientation, glib};

use crate::i18n::{Lang, tr};
use crate::ui::StatusCallback;

type ThemeButtons = Rc<RefCell<Vec<(String, glib::WeakRef<Button>)>>>;

pub fn build_theme_card(status_cb: &StatusCallback, lang: Lang) -> Box {
    let theme_card = Box::new(Orientation::Vertical, 8);
    theme_card.add_css_class("setup-card");

    let theme_head = Box::new(Orientation::Vertical, 8);
    let theme_info = Box::new(Orientation::Vertical, 2);
    theme_info.set_hexpand(true);
    let theme_title = Label::new(Some(tr(
        lang,
        "System Theme & Color Palette",
        "Тема оформления и палитра",
    )));
    theme_title.add_css_class("card-title");
    theme_title.set_xalign(0.0);
    theme_title.set_wrap(true);
    theme_info.append(&theme_title);

    let theme_sub = Label::new(Some(tr(
        lang,
        "Single Source of Truth: synchronized across GTK, Inerium Bar, Kitty, and apps",
        "Единый источник: синхронизирует GTK, Inerium Bar, Kitty, портал и приложения",
    )));
    theme_sub.add_css_class("card-muted");
    theme_sub.set_xalign(0.0);
    theme_sub.set_wrap(true);
    theme_info.append(&theme_sub);

    let selected_theme = Rc::new(RefCell::new(String::new()));
    let selected_theme_name = Rc::new(RefCell::new(String::new()));
    let theme_buttons: ThemeButtons = Rc::new(RefCell::new(Vec::new()));
    let generation = Rc::new(Cell::new(0u64));
    let listener_gen = Rc::new(Cell::new(0u64));
    let watch_child: Rc<RefCell<Option<std::process::Child>>> =
        Rc::new(RefCell::new(None));
    let watch_poll_id: Rc<RefCell<Option<glib::SourceId>>> = Rc::new(RefCell::new(None));
    let is_applying = Rc::new(Cell::new(false));

    let watch_toggle_btn = gtk4::ToggleButton::builder()
        .label(tr(lang, "󰈈 Live Watch", "󰈈 Авто-просмотр"))
        .tooltip_text(tr(lang, "Hot-reload theme on every Ctrl+S save", "Автоматически применять тему при сохранении файла (Ctrl+S)"))
        .build();
    watch_toggle_btn.add_css_class("flat-btn");

    let themes_flow = gtk4::FlowBox::new();
    themes_flow.set_valign(gtk4::Align::Start);
    themes_flow.set_max_children_per_line(5);
    themes_flow.set_min_children_per_line(1);
    themes_flow.set_homogeneous(true);
    themes_flow.set_selection_mode(gtk4::SelectionMode::None);
    themes_flow.set_row_spacing(8);
    themes_flow.set_column_spacing(8);

    let restart_watch: Rc<dyn Fn(&str)> = {
        let watch_child = watch_child.clone();
        let watch_poll_id = watch_poll_id.clone();
        let watch_toggle_btn = watch_toggle_btn.clone();
        let status_cb = status_cb.clone();
        Rc::new(move |theme_id: &str| {
            if let Some(id) = watch_poll_id.borrow_mut().take() {
                id.remove();
            }
            if let Some(mut child) = watch_child.borrow_mut().take() {
                let _ = child.kill();
                let _ = child.wait();
            }
            let id = if theme_id.is_empty() { "current" } else { theme_id };
            match std::process::Command::new("inerium-theme")
                .arg("watch")
                .arg(id)
                .spawn()
            {
                Ok(child) => {
                    watch_child.replace(Some(child));
                    let watch_child_poll = watch_child.clone();
                    let watch_poll_id_c = watch_poll_id.clone();
                    let btn_weak = watch_toggle_btn.downgrade();
                    let status_poll = status_cb.clone();
                    let sid = glib::timeout_add_local(
                        std::time::Duration::from_millis(500),
                        move || {
                            let exited = {
                                let mut guard = watch_child_poll.borrow_mut();
                                if let Some(ref mut ch) = *guard {
                                    match ch.try_wait() {
                                        Ok(Some(st)) => {
                                            *guard = None;
                                            Some(Ok(st))
                                        }
                                        Ok(None) => None,
                                        Err(e) => {
                                            *guard = None;
                                            Some(Err(e))
                                        }
                                    }
                                } else {
                                    *watch_poll_id_c.borrow_mut() = None;
                                    return glib::ControlFlow::Break;
                                }
                            };
                            if let Some(res) = exited {
                                *watch_poll_id_c.borrow_mut() = None;
                                if let Some(b) = btn_weak.upgrade()
                                    && b.is_active()
                                {
                                    b.set_active(false);
                                }
                                let msg = match res {
                                    Ok(st) => match lang {
                                        Lang::En => format!("Live watch exited ({st})"),
                                        Lang::Ru => format!("Live-просмотр завершился ({st})"),
                                    },
                                    Err(e) => format!("Watch error: {e}"),
                                };
                                status_poll.warn(&msg);
                                glib::ControlFlow::Break
                            } else {
                                glib::ControlFlow::Continue
                            }
                        },
                    );
                    *watch_poll_id.borrow_mut() = Some(sid);
                    status_cb.ok(&match lang {
                        Lang::En => format!("Live watch started for '{id}'"),
                        Lang::Ru => format!("Live-просмотр запущен для '{id}'"),
                    });
                }
                Err(e) => {
                    watch_toggle_btn.set_active(false);
                    status_cb.warn(&format!("Watch error: {e}"));
                }
            }
        })
    };

    populate_setup_themes(
        &themes_flow,
        &theme_buttons,
        &generation,
        &selected_theme,
        &selected_theme_name,
        &is_applying,
        &watch_toggle_btn,
        &restart_watch,
        status_cb,
        lang,
    );

    {
        let btns_weak = Rc::downgrade(&theme_buttons);
        let sel_id_weak = Rc::downgrade(&selected_theme);
        let sel_name_weak = Rc::downgrade(&selected_theme_name);
        let listener_gen_c = listener_gen.clone();
        crate::theme::add_theme_listener(move || {
            let (Some(_btns), Some(_sel_id), Some(_sel_name)) = (
                btns_weak.upgrade(),
                sel_id_weak.upgrade(),
                sel_name_weak.upgrade(),
            ) else {
                return false;
            };

            let my_gen = listener_gen_c.get().wrapping_add(1);
            listener_gen_c.set(my_gen);
            let listener_gen_check = listener_gen_c.clone();
            let btns_weak_bg = btns_weak.clone();
            let sel_id_weak_bg = sel_id_weak.clone();
            let sel_name_weak_bg = sel_name_weak.clone();

            glib::MainContext::default().spawn_local(async move {
                let res = gio::spawn_blocking(move || {
                    let current_id = inerium_theme::get_current_theme_id();
                    let available_themes = inerium_theme::load_available_themes();
                    let current_name = available_themes
                        .get(&current_id)
                        .map(|cfg| cfg.theme.name.clone());
                    (current_id, current_name)
                })
                .await;

                if listener_gen_check.get() != my_gen {
                    return;
                }
                let Ok((current_id, current_name)) = res else {
                    return;
                };
                let (Some(btns), Some(sel_id), Some(sel_name)) = (
                    btns_weak_bg.upgrade(),
                    sel_id_weak_bg.upgrade(),
                    sel_name_weak_bg.upgrade(),
                ) else {
                    return;
                };

                sel_id.replace(current_id.clone());
                if let Some(name) = current_name {
                    sel_name.replace(name);
                }
                for (bid, b_weak) in btns.borrow().iter() {
                    if let Some(b) = b_weak.upgrade() {
                        if bid == &current_id {
                            b.add_css_class("active");
                        } else {
                            b.remove_css_class("active");
                        }
                    }
                }
            });
            true
        });
    }

    let new_theme_btn = Button::builder()
        .label(tr(lang, "󰐕 New", "󰐕 Новая"))
        .tooltip_text(tr(lang, "Create a new custom theme", "Создать шаблон новой темы"))
        .build();
    new_theme_btn.add_css_class("flat-btn");
    {
        let flow_c = themes_flow.clone();
        let theme_buttons_c = theme_buttons.clone();
        let generation_c = generation.clone();
        let sel_id_c = selected_theme.clone();
        let sel_name_c = selected_theme_name.clone();
        let is_applying_c = is_applying.clone();
        let watch_btn_c = watch_toggle_btn.clone();
        let restart_watch_c = restart_watch.clone();
        let status_c = status_cb.clone();
        new_theme_btn.connect_clicked(move |btn| {
            btn.set_sensitive(false);
            let btn_c = btn.clone();
            let status_local = status_c.clone();
            let flow_local = flow_c.clone();
            let theme_buttons_local = theme_buttons_c.clone();
            let generation_local = generation_c.clone();
            let sel_id_local = sel_id_c.clone();
            let sel_name_local = sel_name_c.clone();
            let is_applying_local = is_applying_c.clone();
            let watch_btn_local = watch_btn_c.clone();
            let restart_watch_local = restart_watch_c.clone();

            glib::MainContext::default().spawn_local(async move {
                let res = gio::spawn_blocking(move || {
                    let themes_dir = inerium_theme::get_user_themes_dir();
                    let _ = std::fs::create_dir_all(&themes_dir);

                    let mut id = "my-theme".to_string();
                    let mut counter = 2;
                    while themes_dir.join(format!("{id}.toml")).exists() {
                        id = format!("my-theme-{counter}");
                        counter += 1;
                    }

                    let out = std::process::Command::new("inerium-theme")
                        .arg("new")
                        .arg(&id)
                        .output();
                    (id, themes_dir, out)
                })
                .await;

                btn_c.set_sensitive(true);
                if let Ok((id_clone, themes_dir, Ok(out))) = res
                    && out.status.success()
                {
                    let file_path = themes_dir.join(format!("{id_clone}.toml"));
                    std::thread::spawn(move || {
                        if let Ok(mut ch) = std::process::Command::new("xdg-open").arg(&file_path).spawn() {
                            let _ = ch.wait();
                        }
                    });
                    populate_setup_themes(
                        &flow_local,
                        &theme_buttons_local,
                        &generation_local,
                        &sel_id_local,
                        &sel_name_local,
                        &is_applying_local,
                        &watch_btn_local,
                        &restart_watch_local,
                        &status_local,
                        lang,
                    );
                    status_local.ok(&match lang {
                        Lang::En => format!("Theme '{id_clone}' created and opened in editor"),
                        Lang::Ru => format!("Тема '{id_clone}' создана и открыта в редакторе"),
                    });
                } else {
                    status_local.warn(tr(
                        lang,
                        "Failed to create theme",
                        "Не удалось создать тему",
                    ));
                }
            });
        });
    }

    let edit_theme_btn = Button::builder()
        .label(tr(lang, "󰏫 Edit", "󰏫 Изменить"))
        .tooltip_text(tr(lang, "Open current theme file in editor", "Открыть файл текущей темы в текстовом редакторе"))
        .build();
    edit_theme_btn.add_css_class("flat-btn");
    {
        let sel_id_c = selected_theme.clone();
        let status_c = status_cb.clone();
        edit_theme_btn.connect_clicked(move |btn| {
            let id = sel_id_c.borrow().clone();
            if id.is_empty() {
                return;
            }
            btn.set_sensitive(false);
            let btn_weak = btn.downgrade();
            let status_local = status_c.clone();

            glib::MainContext::default().spawn_local(async move {
                let res =
                    gio::spawn_blocking(move || inerium_theme::ensure_user_theme_copy(&id)).await;
                if let Some(btn) = btn_weak.upgrade() {
                    btn.set_sensitive(true);
                }
                match res {
                    Ok(Ok(final_path)) => {
                        let open_path = final_path.clone();
                        std::thread::spawn(move || {
                            if let Ok(mut ch) =
                                std::process::Command::new("xdg-open").arg(&open_path).spawn()
                            {
                                let _ = ch.wait();
                            }
                        });
                        status_local.ok(&match lang {
                            Lang::En => format!("Opened '{}' in editor", final_path.display()),
                            Lang::Ru => format!("Открыт файл '{}'", final_path.display()),
                        });
                    }
                    Ok(Err(e)) => {
                        status_local.error(&match lang {
                            Lang::En => format!("Failed to prepare theme for editing: {e}"),
                            Lang::Ru => format!("Не удалось подготовить тему для редактирования: {e}"),
                        });
                    }
                    Err(e) => {
                        status_local.error(&match lang {
                            Lang::En => format!("Failed to copy theme: {e:?}"),
                            Lang::Ru => format!("Ошибка копирования темы: {e:?}"),
                        });
                    }
                }
            });
        });
    }

    {
        let watch_child_c = watch_child.clone();
        let watch_poll_id_c = watch_poll_id.clone();
        let sel_theme_c = selected_theme.clone();
        let status_cb_c = status_cb.clone();
        let restart_watch_c = restart_watch.clone();
        watch_toggle_btn.connect_toggled(move |btn| {
            if btn.is_active() {
                let cur_id = sel_theme_c.borrow().clone();
                restart_watch_c(&cur_id);
            } else {
                if let Some(id) = watch_poll_id_c.borrow_mut().take() {
                    id.remove();
                }
                if let Some(mut child) = watch_child_c.borrow_mut().take() {
                    let _ = child.kill();
                    let _ = child.wait();
                }
                status_cb_c.ok(tr(lang, "Live watch stopped", "Live-просмотр остановлен"));
            }
        });
    }

    let open_theme_btn = Button::builder()
        .label(tr(lang, "󰉋 Folder", "󰉋 Папка тем"))
        .tooltip_text(tr(lang, "Open ~/.config/inerium/themes", "Открыть папку ~/.config/inerium/themes"))
        .build();
    open_theme_btn.add_css_class("flat-btn");
    open_theme_btn.connect_clicked(|_| {
        let path = inerium_theme::get_user_themes_dir();
        std::thread::spawn(move || {
            let _ = std::fs::create_dir_all(&path);
            if let Ok(mut ch) = std::process::Command::new("xdg-open").arg(&path).spawn() {
                let _ = ch.wait();
            }
        });
    });

    let theme_actions = gtk4::FlowBox::new();
    theme_actions.set_selection_mode(gtk4::SelectionMode::None);
    theme_actions.set_min_children_per_line(2);
    theme_actions.set_max_children_per_line(4);
    theme_actions.set_row_spacing(6);
    theme_actions.set_column_spacing(6);
    theme_actions.insert(&new_theme_btn, -1);
    theme_actions.insert(&edit_theme_btn, -1);
    theme_actions.insert(&watch_toggle_btn, -1);
    theme_actions.insert(&open_theme_btn, -1);

    theme_head.append(&theme_info);
    theme_head.append(&theme_actions);
    theme_card.append(&theme_head);

    theme_card.append(&themes_flow);

    let studio_toggle_btn = gtk4::ToggleButton::builder()
        .label(tr(lang, "󰏘 Palette Studio ▾", "󰏘 Редактор палитры ▾"))
        .active(false)
        .halign(gtk4::Align::Start)
        .build();
    studio_toggle_btn.add_css_class("flat-btn");
    theme_card.append(&studio_toggle_btn);

    let refresh_themes_list: Rc<dyn Fn()> = {
        let flow_w = themes_flow.downgrade();
        let theme_buttons_c = theme_buttons.clone();
        let generation_c = generation.clone();
        let sel_id_c = selected_theme.clone();
        let sel_name_c = selected_theme_name.clone();
        let is_applying_c = is_applying.clone();
        let watch_btn_w = watch_toggle_btn.downgrade();
        let restart_watch_c = restart_watch.clone();
        let status_c = status_cb.clone();
        Rc::new(move || {
            let (Some(flow), Some(watch_btn)) = (flow_w.upgrade(), watch_btn_w.upgrade()) else {
                return;
            };
            populate_setup_themes(
                &flow,
                &theme_buttons_c,
                &generation_c,
                &sel_id_c,
                &sel_name_c,
                &is_applying_c,
                &watch_btn,
                &restart_watch_c,
                &status_c,
                lang,
            );
        })
    };

    let studio_revealer = gtk4::Revealer::builder()
        .transition_type(gtk4::RevealerTransitionType::SlideDown)
        .transition_duration(180)
        .reveal_child(false)
        .build();
    let studio_widget = super::theme_studio::build_theme_studio(status_cb, lang, refresh_themes_list);
    studio_revealer.set_child(Some(&studio_widget));
    theme_card.append(&studio_revealer);

    {
        let rev_weak = studio_revealer.downgrade();
        studio_toggle_btn.connect_toggled(move |btn| {
            let expanded = btn.is_active();
            if let Some(rev) = rev_weak.upgrade() {
                rev.set_reveal_child(expanded);
            }
            btn.set_label(if expanded {
                tr(lang, "󰏘 Palette Studio ▴", "󰏘 Редактор палитры ▴")
            } else {
                tr(lang, "󰏘 Palette Studio ▾", "󰏘 Редактор палитры ▾")
            });
        });
    }

    let watch_child_cleanup = watch_child.clone();
    let watch_poll_cleanup = watch_poll_id.clone();
    let gen_cleanup = generation.clone();
    let listener_gen_cleanup = listener_gen.clone();
    let btns_cleanup = theme_buttons.clone();
    theme_card.connect_destroy(move |_| {
        gen_cleanup.set(gen_cleanup.get().wrapping_add(1));
        listener_gen_cleanup.set(listener_gen_cleanup.get().wrapping_add(1));
        btns_cleanup.borrow_mut().clear();
        if let Some(id) = watch_poll_cleanup.borrow_mut().take() {
            id.remove();
        }
        if let Some(mut child) = watch_child_cleanup.borrow_mut().take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    });

    theme_card
}

#[allow(clippy::too_many_arguments)]
fn populate_setup_themes(
    flow: &gtk4::FlowBox,
    buttons: &ThemeButtons,
    generation: &Rc<Cell<u64>>,
    selected_id: &Rc<RefCell<String>>,
    selected_name: &Rc<RefCell<String>>,
    is_applying: &Rc<Cell<bool>>,
    watch_toggle_btn: &gtk4::ToggleButton,
    restart_watch: &Rc<dyn Fn(&str)>,
    status_cb: &StatusCallback,
    lang: Lang,
) {
    let my_gen = generation.get().wrapping_add(1);
    generation.set(my_gen);

    let flow_w = flow.downgrade();
    let watch_btn_w = watch_toggle_btn.downgrade();
    let buttons = buttons.clone();
    let generation = generation.clone();
    let selected_id = selected_id.clone();
    let selected_name = selected_name.clone();
    let is_applying = is_applying.clone();
    let restart_watch = restart_watch.clone();
    let status_cb = status_cb.clone();

    glib::MainContext::default().spawn_local(async move {
        let res = gio::spawn_blocking(move || {
            let current_id = inerium_theme::get_current_theme_id();
            let available_themes = inerium_theme::load_available_themes();
            let mut themes = Vec::new();
            for (id, cfg) in available_themes {
                let is_active = id == current_id;
                let name = cfg.theme.name.clone();
                let variant = cfg.theme.variant.clone();
                themes.push((id, name, variant, is_active));
            }
            themes
        })
        .await;

        if generation.get() != my_gen {
            return;
        }
        let Ok(themes) = res else {
            return;
        };
        let (Some(flow), Some(watch_toggle_btn)) = (flow_w.upgrade(), watch_btn_w.upgrade()) else {
            return;
        };

        while let Some(child) = flow.first_child() {
            flow.remove(&child);
        }
        buttons.borrow_mut().clear();

        for (id, name, variant, is_active) in themes {
            if is_active {
                selected_id.replace(id.clone());
                selected_name.replace(name.clone());
            }

            let btn = Button::new();
            btn.add_css_class("wall-card");
            btn.set_size_request(116, -1);
            if is_active {
                btn.add_css_class("active");
            }

            let inner = Box::new(Orientation::Vertical, 4);
            inner.set_margin_top(8);
            inner.set_margin_bottom(8);
            inner.set_margin_start(8);
            inner.set_margin_end(8);

            let top_row = Box::new(Orientation::Horizontal, 4);
            let ico_str = if variant == "light" { "󰔏" } else { "󰔎" };
            let ico = Label::new(Some(ico_str));
            ico.add_css_class("card-title");
            top_row.append(&ico);
            inner.append(&top_row);

            let title = Label::new(Some(&name));
            title.add_css_class("card-title");
            title.set_ellipsize(gtk4::pango::EllipsizeMode::End);
            inner.append(&title);

            let badge = Label::new(Some(&format!("[{variant}]")));
            badge.add_css_class("card-muted");
            inner.append(&badge);

            btn.set_child(Some(&inner));

            let id_click = id.clone();
            let name_click = name.clone();
            let status_cb_click = status_cb.clone();
            let btns_ref = buttons.clone();
            let sel_id_c = selected_id.clone();
            let sel_name_c = selected_name.clone();
            let is_applying_c = is_applying.clone();
            let watch_btn_w_click = watch_toggle_btn.downgrade();
            let restart_watch_c = restart_watch.clone();

            btn.connect_clicked(move |_| {
                if is_applying_c.get() {
                    return;
                }
                let prev_id = sel_id_c.borrow().clone();
                let prev_name = sel_name_c.borrow().clone();
                if prev_id == id_click {
                    return;
                }
                is_applying_c.set(true);
                for (bid, b_weak) in btns_ref.borrow().iter() {
                    if let Some(b) = b_weak.upgrade() {
                        if bid == &id_click {
                            b.add_css_class("active");
                        } else {
                            b.remove_css_class("active");
                        }
                    }
                }
                sel_id_c.replace(id_click.clone());
                sel_name_c.replace(name_click.clone());

                status_cb_click.warn(&match lang {
                    Lang::En => format!("Applying theme '{name_click}'..."),
                    Lang::Ru => format!("Применение темы '{name_click}'..."),
                });
                let status_local = status_cb_click.clone();
                let name_local = name_click.clone();
                let id_local = id_click.clone();
                let btns_local = btns_ref.clone();
                let sel_id_local = sel_id_c.clone();
                let sel_name_local = sel_name_c.clone();
                let is_applying_local = is_applying_c.clone();
                let watch_btn_local = watch_btn_w_click.clone();
                let restart_watch_local = restart_watch_c.clone();
                glib::MainContext::default().spawn_local(async move {
                    let id_bg = id_local.clone();
                    let res =
                        gio::spawn_blocking(move || inerium_theme::set_theme_by_id(&id_bg)).await;
                    is_applying_local.set(false);
                    if matches!(res, Ok(Ok(_))) {
                        crate::theme::reload_theme();
                        if let Some(wb) = watch_btn_local.upgrade()
                            && wb.is_active()
                        {
                            restart_watch_local(&id_local);
                        }
                        status_local.ok(&match lang {
                            Lang::En => format!("Theme '{name_local}' applied"),
                            Lang::Ru => format!("Тема '{name_local}' успешно применена"),
                        });
                    } else {
                        sel_id_local.replace(prev_id.clone());
                        sel_name_local.replace(prev_name);
                        for (bid, b_weak) in btns_local.borrow().iter() {
                            if let Some(b) = b_weak.upgrade() {
                                if bid == &prev_id {
                                    b.add_css_class("active");
                                } else {
                                    b.remove_css_class("active");
                                }
                            }
                        }
                        status_local.error(&match lang {
                            Lang::En => format!("Failed to apply theme '{name_local}'"),
                            Lang::Ru => format!("Не удалось применить тему '{name_local}'"),
                        });
                    }
                });
            });

            buttons.borrow_mut().push((id, btn.downgrade()));
            flow.append(&btn);
        }
    });
}
