pub mod control_center_card;
pub mod cursor_fonts_card;
pub mod custom_bg;
pub mod input_overrides;
pub mod night_light_card;
pub mod theme_card;
pub mod theme_studio;
pub mod tuning_card;
pub mod wallpaper_card;

use gtk4::prelude::*;
use gtk4::{ApplicationWindow, Box, Orientation, PolicyType, ScrolledWindow};

use crate::i18n::Lang;
use crate::ui::StatusCallback;

pub fn build_appearance_tab(
    win: ApplicationWindow,
    status_cb: StatusCallback,
    lang: Lang,
) -> ScrolledWindow {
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

    let tuning_card = tuning_card::build_tuning_card(&status_cb, lang);
    content.append(&tuning_card);

    let cursor_fonts_card = cursor_fonts_card::build_cursor_fonts_card(&win, &status_cb, lang);
    content.append(&cursor_fonts_card);

    let wallpaper_handle = wallpaper_card::build_wallpaper_card(&win, &status_cb, lang);
    content.append(&wallpaper_handle.widget);

    let custom_bg_card = custom_bg::build_custom_bg_card(&wallpaper_handle, &status_cb, lang);
    content.append(&custom_bg_card);

    let night_light_card = night_light_card::build_night_light_card(&status_cb, lang);
    content.append(&night_light_card);

    scroll.set_child(Some(&content));
    scroll
}
