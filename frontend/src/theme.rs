use crate::util::{local_get, local_remove, local_set, set_theme_attr};

const THEME_STORAGE: &str = "veilgate-theme";

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Theme {
    System,
    Light,
    Dark,
}

impl Theme {
    pub fn name(self) -> Option<&'static str> {
        match self {
            Theme::System => None,
            Theme::Light => Some("light"),
            Theme::Dark => Some("dark"),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Theme::System => "System",
            Theme::Light => "Light",
            Theme::Dark => "Dark",
        }
    }
}

pub fn load() -> Theme {
    match local_get(THEME_STORAGE).as_deref() {
        Some("light") => Theme::Light,
        Some("dark") => Theme::Dark,
        _ => Theme::System,
    }
}

pub fn apply(theme: Theme) {
    set_theme_attr(theme.name());
    match theme.name() {
        Some(name) => local_set(THEME_STORAGE, name),
        None => local_remove(THEME_STORAGE),
    }
}
