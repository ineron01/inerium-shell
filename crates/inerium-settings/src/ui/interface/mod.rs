pub mod input_overrides;
pub mod theme_card;
pub mod wallpaper_card;

use gtk4::prelude::*;
use gtk4::{ApplicationWindow, Box, Orientation, PolicyType, ScrolledWindow};

use crate::i18n::Lang;
use crate::model::{SetupPaths, ensure_default_wallpapers};
use crate::ui::StatusCallback;

pub fn build_appearance_placeholder_tab(
    win: ApplicationWindow,
    paths: SetupPaths,
    status_cb: StatusCallback,
    lang: Lang,
) -> ScrolledWindow {
    ensure_default_wallpapers(&paths);

    let scroll = ScrolledWindow::builder()
        .hscrollbar_policy(PolicyType::Never)
        .vscrollbar_policy(PolicyType::Automatic)
        .vexpand(true)
        .hexpand(true)
        .build();

    let content = Box::new(Orientation::Vertical, 12);
    content.set_margin_end(4);

    let theme_card = theme_card::build_theme_card(&status_cb, lang);
    content.append(&theme_card);

    let wallpaper_card = wallpaper_card::build_wallpaper_card(&win, &paths, &status_cb, lang);
    content.append(&wallpaper_card);

    scroll.set_child(Some(&content));
    scroll
}
