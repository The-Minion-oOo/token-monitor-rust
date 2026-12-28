use crate::desktop_locale::Language;
use crate::windows::limit_readings::{Kind, Window};

/// A display label only. The collector's name still identifies the quota.
pub(super) fn additional_title(
    language: Language,
    window: &Window,
    siblings: &[Window],
) -> Option<String> {
    if !window.extra {
        return None;
    }
    let Some(name) = window.additional_name() else {
        return Some(
            period(language, window).unwrap_or_else(|| language.phrase("Additional limit").into()),
        );
    };
    let repeated = siblings
        .iter()
        .filter(|sibling| sibling.extra)
        .filter_map(Window::additional_name)
        .filter(|sibling| {
            if name.is_ascii() && sibling.is_ascii() {
                sibling.eq_ignore_ascii_case(name)
            } else {
                sibling.to_lowercase() == name.to_lowercase()
            }
        })
        .nth(1)
        .is_some();
    let name = if name.eq_ignore_ascii_case("gpt-reserve") {
        "Luna Reserve"
    } else {
        name
    };
    Some(if repeated && let Some(period) = period(language, window) {
        format!("{name} · {period}")
    } else {
        name.into()
    })
}

fn period(language: Language, window: &Window) -> Option<String> {
    let minutes = window
        .length
        .filter(|length| length.num_seconds() % 60 == 0)
        .map_or(0, |length| length.num_minutes());
    Some(match minutes {
        0 => language
            .phrase(match window.kind {
                Kind::Session => "Session",
                Kind::Daily => "Daily",
                Kind::Weekly => "Weekly",
                Kind::Billing => "Monthly",
                Kind::Other => return None,
            })
            .into(),
        43_200 => language.phrase("Monthly").into(),
        10_080 => language.phrase("Weekly").into(),
        1_440 => language.phrase("Daily").into(),
        n if n % 10_080 == 0 => format!("{}-week", n / 10_080),
        n if n % 1_440 == 0 => format!("{}-day", n / 1_440),
        n if n % 60 == 0 => format!("{}-hour", n / 60),
        n => format!("{n}-minute"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_repeated_visible_pool_names_show_periods() {
        let pool = |name, minutes| Window::timed(minutes, 25.0, None).pool(Some(name));
        let session = pool("gpt-reserve", 300);
        let weekly = pool("GPT-RESERVE", 10_080);
        let shorter = pool("Spark", 90);
        let monthly = pool("Spark", 43_200);
        let regular = Window::timed(300, 20.0, None);
        let all = [
            session.clone(),
            weekly.clone(),
            shorter.clone(),
            monthly.clone(),
            regular.clone(),
        ];
        let title = |window, siblings| additional_title(Language::English, window, siblings);
        assert_eq!(
            title(&session, &all).as_deref(),
            Some("Luna Reserve · 5-hour")
        );
        assert_eq!(
            title(&weekly, &all).as_deref(),
            Some("Luna Reserve · Weekly")
        );
        assert_eq!(title(&shorter, &all).as_deref(), Some("Spark · 90-minute"));
        assert_eq!(title(&monthly, &all).as_deref(), Some("Spark · Monthly"));
        assert_eq!(
            title(&session, std::slice::from_ref(&session)).as_deref(),
            Some("Luna Reserve")
        );
        assert_eq!(title(&regular, &all), None);
        assert_eq!(session.label, "gpt-reserve 5h");
        assert_eq!(
            session.title(Language::English, false),
            "gpt-reserve Session"
        );
    }
}
