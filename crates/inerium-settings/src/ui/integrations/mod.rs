pub mod cloud_card;
pub mod modules_card;
pub mod novpn_card;

use gtk4::prelude::*;
use gtk4::{Align, Box, Button, Label, Orientation, PolicyType, ScrolledWindow};

use crate::i18n::{Lang, tr};
use crate::model::SetupPaths;
use crate::ui::StatusCallback;

pub fn build_integrations_tab(
    paths: SetupPaths,
    status_cb: StatusCallback,
    lang: Lang,
) -> Box {
    let root = Box::new(Orientation::Vertical, 10);

    // Header card
    let head_card = Box::new(Orientation::Vertical, 8);
    head_card.add_css_class("setup-card");

    let head_info = Box::new(Orientation::Vertical, 2);
    head_info.set_hexpand(true);
    let head_title = Label::new(Some(tr(
        lang,
        "Modules & Integrations",
        "Модули и интеграции",
    )));
    head_title.add_css_class("card-title");
    head_title.set_xalign(0.0);
    head_title.set_wrap(true);
    head_info.append(&head_title);

    let head_sub = Label::new(Some(tr(
        lang,
        "Optional system modules, noVPN split-tunneling, and cloud storage",
        "Опциональные модули системы, раздельное туннелирование noVPN и облачные диски",
    )));
    head_sub.add_css_class("card-muted");
    head_sub.set_xalign(0.0);
    head_sub.set_wrap(true);
    head_info.append(&head_sub);
    head_card.append(&head_info);

    let head_actions = Box::new(Orientation::Horizontal, 6);
    head_actions.set_halign(Align::Start);

    let recheck_btn = Button::with_label(tr(lang, "󰑐 Recheck", "󰑐 Проверить снова"));
    recheck_btn.add_css_class("btn-secondary");
    head_actions.append(&recheck_btn);
    head_card.append(&head_actions);
    root.append(&head_card);

    // Modules & integrations scroll
    let scroll = ScrolledWindow::builder()
        .hscrollbar_policy(PolicyType::Never)
        .vscrollbar_policy(PolicyType::Automatic)
        .vexpand(true)
        .build();
    let scroll_content = Box::new(Orientation::Vertical, 12);

    let (novpn_section, refresh_novpn) = novpn_card::build_novpn_section(status_cb.clone(), lang);
    let (cloud_section, refresh_cloud) = cloud_card::build_cloud_section(status_cb.clone(), lang);

    let (modules_widget, refresh_modules) = modules_card::build_modules_card(
        paths,
        status_cb.clone(),
        lang,
        {
            let refresh_novpn = refresh_novpn.clone();
            let refresh_cloud = refresh_cloud.clone();
            move || {
                refresh_novpn();
                refresh_cloud();
            }
        },
    );
    scroll_content.append(&modules_widget);
    scroll_content.append(&novpn_section);
    scroll_content.append(&cloud_section);

    scroll.set_child(Some(&scroll_content));
    root.append(&scroll);

    recheck_btn.connect_clicked(move |_| {
        refresh_modules();
        refresh_novpn();
        refresh_cloud();
        status_cb.ok(tr(
            lang,
            "Modules and integrations status refreshed",
            "Статус модулей и интеграций обновлён",
        ));
    });

    root
}
