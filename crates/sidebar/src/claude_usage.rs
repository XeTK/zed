//! The "Claude usage" line at the foot of the sidebar, and its popover.

use acp_thread::claude_usage::{ClaudeUsage, UsageWindow};
use chrono::{DateTime, Local, Utc};
use gpui::Task;
use ui::{ContextMenu, PopoverMenu, PopoverMenuHandle, prelude::*};

/// The share of a limit from which it is called out, in words and in colour.
const HIGH_PERCENT: u32 = 80;

fn windows(usage: &ClaudeUsage) -> impl Iterator<Item = (&'static str, UsageWindow)> {
    [("5-hour", usage.five_hour), ("Week", usage.seven_day)]
        .into_iter()
        .filter_map(|(name, window)| Some((name, window?)))
}

fn percent_text(window: UsageWindow) -> String {
    let percent = window.used_percent();
    if percent >= HIGH_PERCENT {
        format!("{percent}% (High)")
    } else {
        format!("{percent}%")
    }
}

fn summary(usage: &ClaudeUsage) -> String {
    let windows = windows(usage)
        .map(|(name, window)| format!("{name} {}", percent_text(window)))
        .collect::<Vec<_>>();
    format!("Claude  {}", windows.join(" · "))
}

fn reset_text(resets_at: DateTime<Utc>, now: DateTime<Utc>) -> String {
    // Rounded up, so that a window about to reset does not read "0 m".
    let minutes = ((resets_at - now).num_seconds().max(0) + 59) / 60;
    if minutes >= 24 * 60 {
        let local = resets_at.with_timezone(&Local);
        format!("resets {}", local.format("%a %H:%M"))
    } else if minutes >= 60 {
        format!("resets in {} h {} m", minutes / 60, minutes % 60)
    } else {
        format!("resets in {minutes} m")
    }
}

fn age_text(updated_at: DateTime<Utc>, now: DateTime<Utc>) -> String {
    match (now - updated_at).num_minutes() {
        ..1 => "Updated just now".to_string(),
        minutes @ 1..60 => format!("Updated {minutes} min ago"),
        minutes => format!("Updated {} h ago", minutes / 60),
    }
}

fn details(usage: &ClaudeUsage, now: DateTime<Utc>) -> Vec<String> {
    windows(usage)
        .map(|(name, window)| {
            format!(
                "{name}: {} used, {}",
                percent_text(window),
                reset_text(window.resets_at, now)
            )
        })
        .chain([age_text(usage.updated_at, now)])
        .collect()
}

/// Redraws as each window resets, so that an idle sidebar does not keep showing it.
pub(crate) fn redraw_at_reset<T: 'static>(cx: &mut Context<T>) -> Task<()> {
    cx.spawn(async move |this, cx| {
        loop {
            let now = Utc::now();
            let next_reset = cx.update(|cx| {
                let usage = ClaudeUsage::current(now, cx)?;
                windows(&usage).map(|(_, window)| window.resets_at).min()
            });
            let Some(wait) = next_reset.and_then(|reset| (reset - now).to_std().ok()) else {
                return;
            };
            cx.background_executor().timer(wait).await;
            if this.update(cx, |_, cx| cx.notify()).is_err() {
                return;
            }
        }
    })
}

/// Nothing until a Claude agent has reported its limits.
pub(crate) fn render_claude_usage(
    handle: PopoverMenuHandle<ContextMenu>,
    cx: &App,
) -> Option<impl IntoElement> {
    let usage = ClaudeUsage::current(Utc::now(), cx)?;
    let color = if windows(&usage).any(|(_, window)| window.used_percent() >= HIGH_PERCENT) {
        Color::Warning
    } else {
        Color::Muted
    };
    Some(
        h_flex()
            .p_1()
            .border_t_1()
            .border_color(cx.theme().colors().border)
            .child(
                PopoverMenu::new("sidebar-claude-usage-menu")
                    .with_handle(handle)
                    .menu(|window, cx| {
                        let now = Utc::now();
                        let usage = ClaudeUsage::current(now, cx)?;
                        Some(ContextMenu::build(window, cx, move |menu, _, _| {
                            details(&usage, now)
                                .into_iter()
                                .fold(menu.header("Claude usage"), ContextMenu::label)
                        }))
                    })
                    .trigger(
                        Button::new("claude-usage", summary(&usage))
                            .label_size(LabelSize::Small)
                            .color(color),
                    )
                    .anchor(gpui::Anchor::BottomLeft),
            ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeDelta;

    #[test]
    fn test_usage_is_spelled_out_in_words_and_numbers() {
        let now = DateTime::from_timestamp(1_800_000_000, 0).expect("a valid time");
        let window = |utilization, minutes| {
            Some(UsageWindow {
                utilization,
                resets_at: now + TimeDelta::minutes(minutes),
            })
        };
        let usage = ClaudeUsage {
            five_hour: window(0.85, 130),
            seven_day: window(0.25, 3 * 24 * 60),
            updated_at: now - TimeDelta::minutes(3),
        };

        assert_eq!(summary(&usage), "Claude  5-hour 85% (High) · Week 25%");
        let weekly_reset = (now + TimeDelta::days(3))
            .with_timezone(&Local)
            .format("%a %H:%M");
        assert_eq!(
            details(&usage, now),
            [
                "5-hour: 85% (High) used, resets in 2 h 10 m".to_string(),
                format!("Week: 25% used, resets {weekly_reset}"),
                "Updated 3 min ago".to_string(),
            ]
        );

        let only_week = ClaudeUsage {
            five_hour: None,
            ..usage
        };
        assert_eq!(summary(&only_week), "Claude  Week 25%");
        assert_eq!(
            reset_text(now + TimeDelta::seconds(30), now),
            "resets in 1 m"
        );
        assert_eq!(age_text(now, now), "Updated just now");
        assert_eq!(age_text(now - TimeDelta::hours(2), now), "Updated 2 h ago");
    }
}
