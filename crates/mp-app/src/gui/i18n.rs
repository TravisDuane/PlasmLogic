//! Languages: only English for now. Main-screen text goes through `t`, so a
//! checked, complete translation can be added later in one place.

/// Settings → Software → Language choices.
pub const LANGS: [&str; 1] = ["English"];

pub fn set(_name: &str) {}

/// Chinese needs its own font (none yet).
pub fn is_cjk() -> bool {
    false
}

/// `s` in the chosen language.
pub fn t(s: &str) -> &str {
    s
}
