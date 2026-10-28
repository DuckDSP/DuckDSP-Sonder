//! Shared value formatting for the panels.

/// A loudness or level value, `–` while there is none.
#[must_use]
pub(crate) fn format_level(v: f32) -> String {
    if v.is_finite() {
        format!("{v:.1}")
    } else {
        "–".to_owned()
    }
}
