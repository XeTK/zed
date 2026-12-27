//! Messages Zed sends to a thread on its own: for now, carrying on after a
//! Claude usage limit resets. Times are wall-clock times, so a run that came
//! due while the computer slept or Zed was closed still happens once.
//!
//! Kept in its own database domain, so upstream migrations stay untouched.

use std::{collections::HashMap, rc::Rc, time::Duration};

use anyhow::{Context as _, Result};
use db::{
    sqlez::{domain::Domain, thread_safe_connection::ThreadSafeConnection},
    sqlez_macros::sql,
};
use gpui::{App, AppContext as _, AsyncApp, Context, Entity, Global, Task, TaskExt as _};
use jiff::{SignedDuration, Timestamp, civil, tz::TimeZone};

use crate::thread_metadata_store::ThreadId;

pub const RESUME_MESSAGE: &str = "My Claude usage limit has reset. First check what was already \
     done, then carry on with the task where you left off.";

const TICK: Duration = Duration::from_secs(15);
/// How long after the reset to send, so that the limit has really lifted.
const AFTER_RESET_SECONDS: i64 = 60;
const GAP_SECONDS: i64 = 60;
const MAX_ATTEMPTS: i64 = 3;

type Row = (ThreadId, bool, Option<i64>, i64, Option<String>, i64);

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Resume {
    pub enabled: bool,
    /// When the limit that stopped the thread resets, in Unix seconds.
    pub reset_at: Option<i64>,
    /// Resumes sent since a turn last succeeded.
    attempts: i64,
    /// Why the thread will not be resumed without you.
    pub needs_you: Option<String>,
    /// Lower for a thread that stopped earlier. Threads on the same limit share a reset
    /// time, so this decides which resumes first.
    queued: i64,
}

impl Resume {
    /// When the resume message goes out, if one is waiting.
    pub fn due_at(&self) -> Option<Timestamp> {
        let reset_at = self.reset_at.filter(|_| self.enabled)?;
        Timestamp::from_second(reset_at.saturating_add(AFTER_RESET_SECONDS)).ok()
    }
}

struct ScheduledRunsDb(ThreadSafeConnection);

impl Domain for ScheduledRunsDb {
    const NAME: &str = stringify!(ScheduledRunsDb);

    const MIGRATIONS: &[&str] = &[
        sql!(
            CREATE TABLE limit_resumes (
                thread_id BLOB PRIMARY KEY,
                enabled INTEGER NOT NULL,
                reset_at INTEGER,
                attempts INTEGER NOT NULL,
                needs_you TEXT
            ) STRICT;
        ),
        sql!(
            ALTER TABLE limit_resumes ADD COLUMN queued INTEGER NOT NULL DEFAULT 0;
        ),
    ];
}

db::static_connection!(ScheduledRunsDb, []);

impl ScheduledRunsDb {
    fn list(&self) -> Result<Vec<Row>> {
        self.select::<Row>(
            "SELECT thread_id, enabled, reset_at, attempts, needs_you, queued FROM limit_resumes",
        )?()
    }

    async fn save(&self, row: Row) -> Result<()> {
        self.write(move |connection| {
            connection.exec_bound::<Row>(
                "INSERT OR REPLACE INTO limit_resumes\
                 (thread_id, enabled, reset_at, attempts, needs_you, queued) VALUES (?, ?, ?, ?, ?, ?)",
            )?(row)
        })
        .await
    }
}

/// Sends the resume message. Returns `Ok` also when the thread is in no state
/// to receive it, which is not worth retrying.
type Sender = Rc<dyn Fn(ThreadId, &mut AsyncApp) -> Task<Result<()>>>;
type Clock = Rc<dyn Fn() -> Timestamp>;

struct GlobalScheduledRuns(Entity<ScheduledRuns>);
impl Global for GlobalScheduledRuns {}

pub struct ScheduledRuns {
    db: ScheduledRunsDb,
    resumes: HashMap<ThreadId, Resume>,
    now: Clock,
    send: Sender,
    next_send_at: Option<Timestamp>,
    /// The thread being opened for a resume. Cleared if you step in meanwhile.
    firing: Option<ThreadId>,
    _load: Task<()>,
    _ticker: Task<()>,
}

pub fn init(cx: &mut App) {
    if cx.has_global::<GlobalScheduledRuns>() {
        return;
    }
    let runs = cx.new(|cx| {
        ScheduledRuns::new(
            open_db(cx),
            Rc::new(Timestamp::now),
            Rc::new(|thread_id, cx| {
                cx.spawn(async move |cx| crate::thread_control::resume_thread(thread_id, cx).await)
            }),
            cx,
        )
    });
    cx.set_global(GlobalScheduledRuns(runs));
}

#[cfg(not(any(test, feature = "test-support")))]
fn open_db(cx: &App) -> ScheduledRunsDb {
    ScheduledRunsDb::global(cx)
}

#[cfg(any(test, feature = "test-support"))]
fn open_db(_cx: &App) -> ScheduledRunsDb {
    let thread = std::thread::current();
    let db_name = format!(
        "SCHEDULED_RUNS_DB_{}",
        thread.name().unwrap_or("unknown_test")
    );
    ScheduledRunsDb(gpui::block_on(db::open_test_db::<ScheduledRunsDb>(
        &db_name,
    )))
}

impl ScheduledRuns {
    fn new(db: ScheduledRunsDb, now: Clock, send: Sender, cx: &mut Context<Self>) -> Self {
        let load = cx.spawn({
            let db = ScheduledRunsDb(db.0.clone());
            async move |this, cx| {
                let rows = match cx.background_spawn(async move { db.list() }).await {
                    Ok(rows) => rows,
                    Err(error) => {
                        log::error!("failed to load scheduled runs: {error:#}");
                        return;
                    }
                };
                this.update(cx, |this, cx| {
                    for (thread_id, enabled, reset_at, attempts, needs_you, queued) in rows {
                        // A change made while loading is newer than the stored row.
                        this.resumes.entry(thread_id).or_insert(Resume {
                            enabled,
                            reset_at,
                            attempts,
                            needs_you,
                            queued,
                        });
                    }
                    cx.notify();
                })
                .ok();
            }
        });
        let ticker = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                if this.update(cx, |this, cx| this.tick(cx)).is_err() {
                    break;
                }
            }
        });
        Self {
            db,
            resumes: HashMap::new(),
            now,
            send,
            next_send_at: None,
            firing: None,
            _load: load,
            _ticker: ticker,
        }
    }

    pub fn try_global(cx: &App) -> Option<Entity<Self>> {
        cx.try_global::<GlobalScheduledRuns>()
            .map(|global| global.0.clone())
    }

    pub fn resume(&self, thread_id: ThreadId) -> Resume {
        self.resumes.get(&thread_id).cloned().unwrap_or_default()
    }

    pub fn now(&self) -> Timestamp {
        (self.now)()
    }

    /// Whether a resume being opened for this thread is still wanted.
    pub fn is_firing(&self, thread_id: ThreadId) -> bool {
        self.firing == Some(thread_id)
    }

    fn change(
        &mut self,
        thread_id: ThreadId,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut Resume),
    ) {
        let before = self.resume(thread_id);
        let mut after = before.clone();
        change(&mut after);
        if after == before {
            return;
        }
        let row = (
            thread_id,
            after.enabled,
            after.reset_at,
            after.attempts,
            after.needs_you.clone(),
            after.queued,
        );
        self.resumes.insert(thread_id, after);
        let db = ScheduledRunsDb(self.db.0.clone());
        // Spawned on the foreground so that saves keep their order.
        cx.spawn(async move |_, _| db.save(row).await)
            .detach_and_log_err(cx);
        cx.notify();
    }

    pub fn set_enabled(&mut self, thread_id: ThreadId, enabled: bool, cx: &mut Context<Self>) {
        let now = self.now().as_second();
        if !enabled {
            self.stop_firing(thread_id);
        }
        self.change(thread_id, cx, |resume| {
            resume.enabled = enabled;
            resume.needs_you = None;
            resume.attempts = 0;
            // Ticking the box long after the reset must not send at once.
            if enabled && resume.reset_at.is_some_and(|reset_at| reset_at <= now) {
                resume.reset_at = None;
            }
        });
    }

    fn stop_firing(&mut self, thread_id: ThreadId) {
        if self.firing == Some(thread_id) {
            self.firing = None;
        }
    }

    /// A message was sent, the turn was cancelled or the resume was dismissed:
    /// whatever was waiting for this thread is no longer wanted.
    pub fn interrupted(&mut self, thread_id: ThreadId, cx: &mut Context<Self>) {
        self.stop_firing(thread_id);
        self.change(thread_id, cx, |resume| {
            resume.reset_at = None;
            resume.needs_you = None;
        });
    }

    pub fn turn_succeeded(&mut self, thread_id: ThreadId, cx: &mut Context<Self>) {
        self.change(thread_id, cx, |resume| resume.attempts = 0);
    }

    /// A turn failed. `reset_at` is set when it was a limit that says when it lifts.
    pub fn turn_failed(
        &mut self,
        thread_id: ThreadId,
        reset_at: Option<Timestamp>,
        cx: &mut Context<Self>,
    ) {
        let reset_at = reset_at.map(|reset_at| reset_at.as_second());
        let last_queued = self.resumes.values().map(|resume| resume.queued).max();
        self.change(thread_id, cx, |resume| {
            // A thread that is already waiting keeps its place.
            if resume.reset_at.is_none() && reset_at.is_some() {
                resume.queued = last_queued.unwrap_or(0) + 1;
            }
            if resume.enabled && resume.attempts >= MAX_ATTEMPTS {
                resume.reset_at = None;
                resume.needs_you = Some(format!("Stopped after {MAX_ATTEMPTS} resumes failed"));
            } else {
                resume.reset_at = reset_at;
                resume.needs_you = (resume.enabled && reset_at.is_none())
                    .then(|| "Claude gave no reset time, so this needs you".to_string());
            }
        });
        // The limit is the account's, so every other waiting thread waits too.
        let Some(reset_at) = reset_at else {
            return;
        };
        let held: Vec<ThreadId> = self
            .resumes
            .iter()
            .filter(|(_, resume)| resume.reset_at.is_some_and(|other| other < reset_at))
            .map(|(thread_id, _)| *thread_id)
            .collect();
        for thread_id in held {
            self.change(thread_id, cx, |resume| resume.reset_at = Some(reset_at));
        }
    }

    fn tick(&mut self, cx: &mut Context<Self>) {
        let now = self.now();
        if self.firing.is_some() || self.next_send_at.is_some_and(|next| now < next) {
            return;
        }
        let Some((due_at, _, thread_id)) = self
            .resumes
            .iter()
            .filter_map(|(thread_id, resume)| Some((resume.due_at()?, resume.queued, *thread_id)))
            .min_by_key(|(due_at, queued, _)| (*due_at, *queued))
        else {
            return;
        };
        if now < due_at {
            return;
        }
        let reset_at = self.resume(thread_id).reset_at;
        self.next_send_at = now.checked_add(SignedDuration::from_secs(GAP_SECONDS)).ok();
        self.firing = Some(thread_id);
        // Cleared before sending, so that a crash cannot send it twice.
        self.change(thread_id, cx, |resume| {
            resume.reset_at = None;
            resume.attempts += 1;
        });
        let send = (self.send)(thread_id, &mut cx.to_async());
        cx.spawn(async move |this, cx| {
            let result = send.await;
            this.update(cx, |this, cx| {
                let still_wanted = this.is_firing(thread_id);
                this.stop_firing(thread_id);
                let Err(error) = result else {
                    return;
                };
                log::warn!("could not resume a thread after its limit reset: {error:#}");
                if !still_wanted {
                    return;
                }
                this.change(thread_id, cx, |resume| {
                    if resume.attempts >= MAX_ATTEMPTS {
                        resume.needs_you = Some(format!("Could not resume: {error:#}"));
                    } else {
                        resume.reset_at = reset_at;
                    }
                });
            })
        })
        .detach_and_log_err(cx);
    }
}

/// The reset time in a message such as
/// `You've hit your limit · resets 9:50pm (Europe/London)`. Claude Code leaves
/// the minutes out on the hour, and adds the date when it is over a day away.
pub fn parse_reset(message: &str, now: Timestamp) -> Option<Timestamp> {
    let (_, after) = message.rsplit_once("resets ")?;
    let (when, after) = after.split_once('(')?;
    let (zone, _) = after.split_once(')')?;
    let zone = TimeZone::get(zone.trim()).ok()?;
    let words: Vec<&str> = when
        .split([' ', ','])
        .filter(|word| !word.is_empty() && *word != "at")
        .collect();
    let (time, date) = words.split_last()?;
    let time = parse_time(time)?;
    // A message read just after its reset must not be taken to mean tomorrow.
    let earliest = now.checked_sub(SignedDuration::from_mins(10)).ok()?;
    let today = now.to_zoned(zone.clone()).date();
    let dates = match date {
        [] => vec![today.yesterday().ok()?, today, today.tomorrow().ok()?],
        [month, day, year @ ..] => {
            const MONTHS: [&str; 12] = [
                "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
            ];
            let month = MONTHS.iter().position(|name| name == month)? as i8 + 1;
            let day = day.parse().ok()?;
            match year {
                [] => vec![
                    civil::Date::new(today.year(), month, day).ok()?,
                    civil::Date::new(today.year() + 1, month, day).ok()?,
                ],
                [year] => vec![civil::Date::new(year.parse().ok()?, month, day).ok()?],
                _ => return None,
            }
        }
        _ => return None,
    };
    dates.into_iter().find_map(|date| {
        let ambiguous = zone.to_ambiguous_zoned(date.to_datetime(time));
        // When the clocks go back the same time happens twice.
        [ambiguous.clone().compatible(), ambiguous.later()]
            .into_iter()
            .filter_map(|zoned| Some(zoned.ok()?.timestamp()))
            .find(|reset| *reset >= earliest)
    })
}

fn parse_time(text: &str) -> Option<civil::Time> {
    let (clock, afternoon) = match text.strip_suffix("am") {
        Some(clock) => (clock, false),
        None => (text.strip_suffix("pm")?, true),
    };
    let (hour, minute) = clock.split_once(':').unwrap_or((clock, "0"));
    let hour: i8 = hour.parse().ok()?;
    if !(1..=12).contains(&hour) {
        return None;
    }
    let hour = hour % 12 + if afternoon { 12 } else { 0 };
    civil::Time::new(hour, minute.parse().ok()?, 0, 0).ok()
}

/// When the limit behind a failed turn lifts, if it was a limit that says so.
/// The adapter's structured time is preferred, but it is only there when the
/// model had already answered earlier in the same turn.
pub fn limit_reset(
    error: &anyhow::Error,
    usage_meta: Option<&serde_json::Map<String, serde_json::Value>>,
    now: Timestamp,
) -> Option<Timestamp> {
    let protocol = acp_thread::ProtocolErrorInfo::from_error(error);
    let message = protocol.map_or_else(|| error.to_string(), |protocol| protocol.message.into());
    let error_kind = protocol.and_then(|protocol| protocol.data?.get("errorKind")?.as_str());
    if error_kind != Some("rate_limit")
        && !message.contains("You've hit your")
        && !message.contains("You've reached your")
    {
        return None;
    }
    let structured = || {
        let limit = usage_meta?.get("_claude/rateLimit")?;
        if limit.get("status")?.as_str()? != "rejected" {
            return None;
        }
        Timestamp::from_second(limit.get("resetsAt")?.as_i64()?)
            .ok()
            .filter(|reset| *reset > now)
    };
    structured().or_else(|| parse_reset(&message, now))
}

/// "14:05", with the day when it is not today.
pub fn describe_time(time: Timestamp, now: Timestamp) -> Result<String> {
    let zone = TimeZone::system();
    let time = time.to_zoned(zone.clone());
    let format = if time.date() == now.to_zoned(zone).date() {
        "%H:%M"
    } else {
        "%a %-d %b, %H:%M"
    };
    jiff::fmt::strtime::format(format, &time).context("formatting a time")
}

#[cfg(test)]
impl ScheduledRuns {
    pub(crate) fn start_firing(&mut self, thread_id: ThreadId) {
        self.firing = Some(thread_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;
    use std::cell::{Cell, RefCell};

    fn at(text: &str) -> Timestamp {
        text.parse().expect("a timestamp")
    }

    fn reset(message: &str, now: &str) -> Option<String> {
        parse_reset(message, at(now)).map(|time| time.to_string())
    }

    #[test]
    fn reset_times_are_read_from_the_message() {
        let spend = "Internal error: You've hit your monthly spend limit · your 5-hour limit \
                     resets 9:50pm (Europe/London)";
        assert_eq!(
            reset(spend, "2026-01-10T18:00:00Z").as_deref(),
            Some("2026-01-10T21:50:00Z")
        );
        // Without minutes, and in summer time.
        assert_eq!(
            reset("resets 11pm (Europe/London)", "2026-07-10T18:00:00Z").as_deref(),
            Some("2026-07-10T22:00:00Z")
        );
        // Midnight and after are tomorrow.
        assert_eq!(
            reset("resets 12am (Europe/London)", "2026-01-10T22:00:00Z").as_deref(),
            Some("2026-01-11T00:00:00Z")
        );
        assert_eq!(
            reset("resets 2am (Europe/London)", "2026-01-10T23:00:00Z").as_deref(),
            Some("2026-01-11T02:00:00Z")
        );
        // Read just after the reset, it is not a day away.
        assert_eq!(
            reset("resets 9pm (Europe/London)", "2026-01-10T21:00:30Z").as_deref(),
            Some("2026-01-10T21:00:00Z")
        );
        assert_eq!(
            reset("resets 11:59pm (Europe/London)", "2026-01-11T00:00:30Z").as_deref(),
            Some("2026-01-10T23:59:00Z")
        );
        for dated in ["Jan 13, 9am", "Jan 13 at 9am"] {
            assert_eq!(
                reset(
                    &format!("resets {dated} (Europe/London)"),
                    "2026-01-10T18:00:00Z"
                )
                .as_deref(),
                Some("2026-01-13T09:00:00Z")
            );
        }
        assert_eq!(
            reset(
                "resets Jan 2, 2027, 9am (Europe/London)",
                "2026-12-30T18:00:00Z"
            )
            .as_deref(),
            Some("2027-01-02T09:00:00Z")
        );
        assert_eq!(
            reset("Credit balance is too low", "2026-01-10T18:00:00Z"),
            None
        );
        assert_eq!(
            reset("resets soon (Europe/London)", "2026-01-10T18:00:00Z"),
            None
        );
        assert_eq!(
            reset("resets 9pm (Nowhere/Town)", "2026-01-10T18:00:00Z"),
            None
        );
    }

    #[test]
    fn reset_times_cross_daylight_saving() {
        // The clocks go forward at 1am on 29 March 2026.
        assert_eq!(
            reset("resets 3am (Europe/London)", "2026-03-28T23:00:00Z").as_deref(),
            Some("2026-03-29T02:00:00Z")
        );
        // 1:30am does not exist that night; an hour later is used.
        assert_eq!(
            reset("resets 1:30am (Europe/London)", "2026-03-28T23:00:00Z").as_deref(),
            Some("2026-03-29T01:30:00Z")
        );
        // The clocks go back at 2am on 25 October 2026, so 1:30am happens twice.
        assert_eq!(
            reset("resets 1:30am (Europe/London)", "2026-10-24T23:00:00Z").as_deref(),
            Some("2026-10-25T00:30:00Z")
        );
        assert_eq!(
            reset("resets 1:30am (Europe/London)", "2026-10-25T01:00:00Z").as_deref(),
            Some("2026-10-25T01:30:00Z")
        );
    }

    #[test]
    fn a_limit_is_told_apart_from_other_failures() {
        let now = at("2026-01-10T18:00:00Z");
        let error = |kind: &str, message: &str| {
            let mut error = agent_client_protocol::v2::schema::Error::internal_error();
            error.message = message.into();
            anyhow::Error::from(error.data(serde_json::json!({ "errorKind": kind })))
        };
        let limit = error(
            "rate_limit",
            "You've hit your limit · resets 9pm (Europe/London)",
        );
        assert_eq!(
            limit_reset(&limit, None, now),
            Some(at("2026-01-10T21:00:00Z"))
        );
        let meta = |resets_at: i64| {
            serde_json::json!({
                "_claude/rateLimit": { "status": "rejected", "resetsAt": resets_at }
            })
        };
        let later = at("2026-01-10T21:07:00Z");
        assert_eq!(
            limit_reset(&limit, meta(later.as_second()).as_object(), now),
            Some(later)
        );
        // A report left over from an earlier limit is ignored.
        assert_eq!(
            limit_reset(&limit, meta(1).as_object(), now),
            Some(at("2026-01-10T21:00:00Z"))
        );
        for other in [
            error("billing_error", "Credit balance is too low"),
            error("authentication_failed", "Please sign in"),
            anyhow::anyhow!("something else that resets 9pm (Europe/London)"),
        ] {
            assert_eq!(limit_reset(&other, None, now), None);
        }
    }

    struct Harness {
        runs: Entity<ScheduledRuns>,
        now: Rc<Cell<Timestamp>>,
        sent: Rc<RefCell<Vec<ThreadId>>>,
    }

    impl Harness {
        fn new(cx: &mut TestAppContext) -> Self {
            let now = Rc::new(Cell::new(at("2026-01-10T18:00:00Z")));
            let sent = Rc::new(RefCell::new(Vec::new()));
            let runs = cx.new(|cx| {
                let clock = now.clone();
                let sent = sent.clone();
                ScheduledRuns::new(
                    open_db(cx),
                    Rc::new(move || clock.get()),
                    Rc::new(move |thread_id, _| {
                        sent.borrow_mut().push(thread_id);
                        Task::ready(Ok(()))
                    }),
                    cx,
                )
            });
            cx.run_until_parked();
            Self { runs, now, sent }
        }

        fn pass(&self, seconds: i64, cx: &mut TestAppContext) {
            self.now.set(
                self.now
                    .get()
                    .checked_add(SignedDuration::from_secs(seconds))
                    .expect("in range"),
            );
            cx.executor().advance_clock(TICK);
            cx.run_until_parked();
        }

        /// A ticked thread that stopped on a limit lifting in `seconds`.
        fn stopped(&self, seconds: i64, cx: &mut TestAppContext) -> ThreadId {
            let thread_id = ThreadId::new();
            let reset_at = self
                .now
                .get()
                .checked_add(SignedDuration::from_secs(seconds));
            self.runs.update(cx, |runs, cx| {
                runs.set_enabled(thread_id, true, cx);
                runs.turn_failed(thread_id, reset_at.ok(), cx);
            });
            thread_id
        }

        fn sent(&self) -> Vec<ThreadId> {
            self.sent.borrow().clone()
        }
    }

    #[gpui::test]
    async fn a_thread_resumes_once_shortly_after_the_reset(cx: &mut TestAppContext) {
        let harness = Harness::new(cx);
        let thread = harness.stopped(3600, cx);
        harness.pass(3600, cx);
        assert_eq!(harness.sent(), []);
        harness.pass(AFTER_RESET_SECONDS, cx);
        assert_eq!(harness.sent(), [thread]);
        harness.pass(86_400, cx);
        assert_eq!(harness.sent(), [thread]);
    }

    #[gpui::test]
    async fn a_reset_missed_while_closed_is_caught_up_after_a_restart(cx: &mut TestAppContext) {
        let before = Harness::new(cx);
        let thread = before.stopped(3600, cx);
        cx.run_until_parked();
        // Stands in for quitting: the old store no longer ticks usefully.
        before.runs.update(cx, |runs, _| runs.resumes.clear());

        let after = Harness::new(cx);
        assert!(
            after
                .runs
                .read_with(cx, |runs, _| runs.resume(thread).enabled)
        );
        // Also what waking from sleep looks like: the wall clock has jumped.
        after.pass(86_400, cx);
        after.pass(600, cx);
        assert_eq!(after.sent(), [thread]);
    }

    #[gpui::test]
    async fn threads_resume_one_at_a_time_and_a_new_limit_holds_the_rest(cx: &mut TestAppContext) {
        let harness = Harness::new(cx);
        let first = harness.stopped(100, cx);
        let second = harness.stopped(200, cx);
        let third = harness.stopped(300, cx);
        harness.pass(3600, cx);
        assert_eq!(harness.sent(), [first]);
        harness.pass(1, cx);
        assert_eq!(harness.sent(), [first]);

        let reset_at = harness
            .now
            .get()
            .checked_add(SignedDuration::from_secs(1000));
        harness
            .runs
            .update(cx, |runs, cx| runs.turn_failed(first, reset_at.ok(), cx));
        harness.pass(500, cx);
        assert_eq!(harness.sent(), [first]);
        harness.pass(600, cx);
        harness.pass(GAP_SECONDS, cx);
        harness.pass(GAP_SECONDS, cx);
        // The first thread stopped again, so it goes to the back.
        assert_eq!(harness.sent(), [first, second, third, first]);
    }

    #[gpui::test]
    async fn the_order_threads_stopped_in_survives_a_restart(cx: &mut TestAppContext) {
        let before = Harness::new(cx);
        let stopped: Vec<ThreadId> = (0..5).map(|_| before.stopped(3600, cx)).collect();
        cx.run_until_parked();
        before.runs.update(cx, |runs, _| runs.resumes.clear());

        let after = Harness::new(cx);
        after.pass(86_400, cx);
        for _ in 1..stopped.len() {
            after.pass(GAP_SECONDS, cx);
        }
        assert_eq!(after.sent(), stopped);
    }

    #[gpui::test]
    async fn resuming_stops_after_repeated_failures(cx: &mut TestAppContext) {
        let harness = Harness::new(cx);
        let thread = harness.stopped(10, cx);
        for _ in 0..10 {
            harness.pass(3600, cx);
            let reset_at = harness.now.get().checked_add(SignedDuration::from_secs(10));
            harness
                .runs
                .update(cx, |runs, cx| runs.turn_failed(thread, reset_at.ok(), cx));
        }
        assert_eq!(harness.sent().len() as i64, MAX_ATTEMPTS);
        assert!(
            harness
                .runs
                .read_with(cx, |runs, _| runs.resume(thread).needs_you.is_some())
        );
    }

    #[gpui::test]
    async fn stepping_in_or_unticking_stops_the_resume(cx: &mut TestAppContext) {
        let harness = Harness::new(cx);
        let interrupted = harness.stopped(100, cx);
        let unticked = harness.stopped(100, cx);
        let no_reset = ThreadId::new();
        harness.runs.update(cx, |runs, cx| {
            runs.interrupted(interrupted, cx);
            runs.set_enabled(unticked, false, cx);
            runs.set_enabled(no_reset, true, cx);
            runs.turn_failed(no_reset, None, cx);
        });
        harness.pass(3600, cx);
        assert_eq!(harness.sent(), []);
        // Ticking again long after the reset does not send at once.
        harness
            .runs
            .update(cx, |runs, cx| runs.set_enabled(unticked, true, cx));
        harness.pass(1, cx);
        assert_eq!(harness.sent(), []);
    }
}
