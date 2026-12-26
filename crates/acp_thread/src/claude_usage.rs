//! Plan limits of the Claude subscription behind the `claude-acp` agent.
//!
//! The bridge forwards Claude Code's rate-limit events in the `_meta` of
//! `usage_update`. The `unifiedWindows` field in them is not a documented API, so
//! when it is missing the numbers are dropped, never kept or guessed.
//!
//! shortcut: a Claude-specific key, replace it with the ACP quota updates once the
//! bridge sends them.

use agent_client_protocol::v2::schema as acp_v2;
use chrono::{DateTime, Utc};
use gpui::{App, BorrowAppContext as _, Global};
use serde_json::Value;

const RATE_LIMIT_META_KEY: &str = "_claude/rateLimit";

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UsageWindow {
    /// The share of the limit used, where 1.0 is all of it.
    pub utilization: f64,
    pub resets_at: DateTime<Utc>,
}

impl UsageWindow {
    pub fn used_percent(&self) -> u32 {
        // `as` saturates, so a negative or absurd value cannot wrap.
        (self.utilization * 100.0).round() as u32
    }

    fn parse(window: &Value) -> Option<Self> {
        Some(Self {
            utilization: window.get("utilization")?.as_f64()?,
            resets_at: DateTime::from_timestamp(window.get("resetsAt")?.as_i64()?, 0)?,
        })
    }
}

/// The limits belong to the account, so there is one copy for the whole app.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClaudeUsage {
    pub five_hour: Option<UsageWindow>,
    pub seven_day: Option<UsageWindow>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Default)]
pub struct ClaudeUsageStore(Option<ClaudeUsage>);

impl Global for ClaudeUsageStore {}

impl ClaudeUsage {
    /// Replaces the app's copy. `None` hides the limits.
    pub fn set(usage: Option<Self>, cx: &mut App) {
        cx.default_global::<ClaudeUsageStore>();
        cx.update_global::<ClaudeUsageStore, _>(|store, _| store.0 = usage);
    }

    /// The latest limits, without the windows that have reset since.
    pub fn current(now: DateTime<Utc>, cx: &App) -> Option<Self> {
        let mut usage = cx.try_global::<ClaudeUsageStore>()?.0?;
        usage.five_hour = usage.five_hour.filter(|window| window.resets_at > now);
        usage.seven_day = usage.seven_day.filter(|window| window.resets_at > now);
        (usage.five_hour.is_some() || usage.seven_day.is_some()).then_some(usage)
    }
}

/// Takes the limits from the `_meta` of a usage update, if it carries a
/// rate-limit event.
pub(crate) fn record(meta: &acp_v2::Meta, cx: &mut App) {
    let Some(info) = meta.get(RATE_LIMIT_META_KEY) else {
        return;
    };
    let window = |name: &str| {
        info.get("unifiedWindows")
            .and_then(|windows| windows.get(name))
            .and_then(UsageWindow::parse)
    };
    let (five_hour, seven_day) = (window("five_hour"), window("seven_day"));
    let usage = (five_hour.is_some() || seven_day.is_some()).then(|| ClaudeUsage {
        five_hour,
        seven_day,
        updated_at: Utc::now(),
    });
    ClaudeUsage::set(usage, cx);
}
