//! Shared theme types, palette models, detection, loaders, emitters, application, and ANSI/VTE tokens for Inerium Shell.

pub mod appearance;
pub mod apply;
pub mod detect;
pub mod emit;
pub mod loader;
pub mod model;
pub mod tokens;
pub mod vte;

pub use appearance::{
    appearance_css_path, apply_accent_override, apply_appearance_overrides,
    build_hyprctl_eval_code, emit_appearance_css, emit_appearance_lua, generated_dir,
    hypr_colors_lua_path, load_appearance_config, normalize_accent_hex, normalize_cursor_theme,
    normalize_font_name, read_appearance_css, read_theme_vars_css, save_appearance_config,
    theme_vars_css_path, write_appearance_css, write_appearance_lua, AppearanceConfig,
    DEFAULT_BORDER_GRADIENT, DEFAULT_BORDER_GRADIENT_ANGLE,
};
pub use apply::{apply_theme, apply_theme_raw, apply_theme_with_overrides};
pub use detect::{detect_theme, is_dark_theme, ThemeMode};
pub use emit::*;
pub use loader::*;
pub use model::{DisplayConfig, Palette, Rgba, ThemeConfig, ThemeMeta, Typography};
pub use tokens::{DRAGON_VARS, LOTUS_VARS, THEME_ALIASES};
pub use vte::{compute_vte_palette, compute_vte_palette_hex, VtePalette};
