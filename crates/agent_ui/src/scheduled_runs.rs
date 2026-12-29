//! Messages Zed sends to a thread on its own: carrying on after a Claude usage
//! limit resets, and messages you scheduled. Times are wall-clock times, so a
//! run that came due while the computer slept or Zed was closed still happens
//! once.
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

use crate::thread_metadata_store::{ThreadId, ThreadMetadataStore};

pub const RESUME_MESSAGE: &str = "My Claude usage limit has reset. First check what was already \
     done, then carry on with the task where you left off.";

const TICK: Duration = Duration::from_secs(15);
/// How long after the reset to send, so that the limit has really lifted.
const AFTER_RESET_SECONDS: i64 = 60;
const GAP_SECONDS: i64 = 60;
const MAX_ATTEMPTS: i64 = 3;
/// Opening a thread can hang, and nothing else is sent until its send returns,
/// so a send that takes this long counts as failed.
const SEND_TIMEOUT: Duration = Duration::from_secs(120);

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
    /// Not before this, because the thread was busy. Not stored: after a restart only
    /// the reset time decides when the resume is due.
    retry_at: Option<i64>,
}

impl Resume {
    /// When the resume message goes out, if one is waiting.
    pub fn due_at(&self) -> Option<Timestamp> {
        let reset_at = self.reset_at.filter(|_| self.enabled)?;
        let due = reset_at.saturating_add(AFTER_RESET_SECONDS);
        Timestamp::from_second(due.max(self.retry_at.unwrap_or(due))).ok()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Repeat {
    Once,
    Daily,
    Weekdays,
    Weekly,
}

impl Repeat {
    pub const ALL: [Self; 4] = [Self::Once, Self::Daily, Self::Weekdays, Self::Weekly];

    pub fn label(self) -> &'static str {
        match self {
            Self::Once => "Once",
            Self::Daily => "Daily",
            Self::Weekdays => "Weekdays",
            Self::Weekly => "Weekly",
        }
    }

    fn from_stored(value: i64) -> Self {
        usize::try_from(value)
            .ok()
            .and_then(|index| Self::ALL.get(index).copied())
            .unwrap_or(Self::Once)
    }

    /// The first time after `after` that this repeats, counting from `first`.
    /// Steps through calendar days, so the time of day survives daylight saving.
    fn next(self, first: civil::DateTime, after: Timestamp, zone: &TimeZone) -> Option<Timestamp> {
        let mut date = after
            .to_zoned_datetime(zone.clone())
            .date()
            .yesterday()
            .ok()?
            .max(first.date());
        // A week, plus the day before and the weekend, always holds a match.
        for _ in 0..10 {
            let matches = match self {
                Self::Once => date == first.date(),
                Self::Daily => true,
                Self::Weekdays => !matches!(
                    date.weekday(),
                    civil::Weekday::Saturday | civil::Weekday::Sunday
                ),
                Self::Weekly => date.weekday() == first.date().weekday(),
            };
            if matches {
                let time = date
                    .to_datetime(first.time())
                    .to_zoned_datetime(zone.clone())
                    .ok()?
                    .timestamp();
                if time > after {
                    return Some(time);
                }
            }
            date = date.tomorrow().ok()?;
        }
        None
    }
}

/// A message you asked to have sent to a thread.
#[derive(Clone, Debug, PartialEq)]
pub struct Scheduled {
    pub thread_id: ThreadId,
    pub message: String,
    /// The first run, as a local date and time.
    first: civil::DateTime,
    pub repeat: Repeat,
    /// `None` for a one-off that has been sent.
    pub next_at: Option<Timestamp>,
    /// Runs in a row that failed.
    attempts: i64,
    pub paused: bool,
    pub note: Option<String>,
}

type ScheduleRow = (
    ThreadId,
    ThreadId,
    String,
    String,
    i64,
    Option<i64>,
    i64,
    bool,
    Option<String>,
);

/// "09:30" means the next time it is that; "2027-01-05 09:30" means that day.
pub fn parse_when(text: &str, now: Timestamp, zone: &TimeZone) -> Option<civil::DateTime> {
    let text = text.trim();
    let time_of_day = |text: &str| {
        let (hour, minute) = text.split_once(':')?;
        civil::Time::new(hour.parse().ok()?, minute.parse().ok()?, 0, 0).ok()
    };
    if let Some((date, time)) = text.split_once(' ') {
        return Some(
            date.parse::<civil::Date>()
                .ok()?
                .to_datetime(time_of_day(time.trim())?),
        );
    }
    let time = time_of_day(text)?;
    let now = now.to_zoned_datetime(zone.clone()).datetime();
    let today = now.date().to_datetime(time);
    // The minute being typed in still counts as today.
    if (time.hour(), time.minute()) >= (now.time().hour(), now.time().minute()) {
        Some(today)
    } else {
        Some(now.date().tomorrow().ok()?.to_datetime(time))
    }
}

/// What Zed sends to a thread on its own.
pub enum Unattended {
    /// Carries on after a Claude usage limit has reset.
    Resume,
    /// A message you scheduled.
    Scheduled(String),
}

impl Unattended {
    pub fn text(self) -> String {
        match self {
            Self::Resume => RESUME_MESSAGE.to_string(),
            Self::Scheduled(message) => message,
        }
    }
}

/// What became of a message Zed tried to send.
#[derive(Debug, PartialEq)]
pub enum Outcome {
    Sent,
    /// Try again once the thread is idle.
    Busy,
    /// The thread is archived or deleted.
    Gone,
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
        sql!(
            CREATE TABLE scheduled_messages (
                id BLOB PRIMARY KEY,
                thread_id BLOB NOT NULL,
                message TEXT NOT NULL,
                first TEXT NOT NULL,
                repeat INTEGER NOT NULL,
                next_at INTEGER,
                attempts INTEGER NOT NULL,
                paused INTEGER NOT NULL,
                note TEXT
            ) STRICT;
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

    fn list_schedules(&self) -> Result<Vec<ScheduleRow>> {
        self.select::<ScheduleRow>(
            "SELECT id, thread_id, message, first, repeat, next_at, attempts, paused, note \
             FROM scheduled_messages",
        )?()
    }

    async fn save_schedule(&self, row: ScheduleRow) -> Result<()> {
        self.write(move |connection| {
            connection.exec_bound::<ScheduleRow>(
                "INSERT OR REPLACE INTO scheduled_messages\
                 (id, thread_id, message, first, repeat, next_at, attempts, paused, note) \
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
            )?(row)
        })
        .await
    }

    async fn delete_schedule(&self, id: ThreadId) -> Result<()> {
        self.write(move |connection| {
            connection.exec_bound::<ThreadId>("DELETE FROM scheduled_messages WHERE id = ?")?(id)
        })
        .await
    }
}

/// Sends a message to a thread.
type Sender = Rc<dyn Fn(ThreadId, Unattended, &mut AsyncApp) -> Task<Result<Outcome>>>;
type Clock = Rc<dyn Fn() -> Timestamp>;

struct GlobalScheduledRuns(Entity<ScheduledRuns>);
impl Global for GlobalScheduledRuns {}

pub struct ScheduledRuns {
    db: ScheduledRunsDb,
    resumes: HashMap<ThreadId, Resume>,
    /// Keyed by an id of its own, of the same kind as a thread's.
    schedules: HashMap<ThreadId, Scheduled>,
    /// Schedules whose thread was busy, and when to look again.
    not_before: HashMap<ThreadId, Timestamp>,
    /// The schedule whose message each thread is answering.
    running: HashMap<ThreadId, ThreadId>,
    /// Scheduled messages wait for the last limit seen to lift.
    blocked_until: Option<Timestamp>,
    zone: TimeZone,
    now: Clock,
    send: Sender,
    next_send_at: Option<Timestamp>,
    /// The thread being opened to send to, and the schedule if it is for one.
    /// Cleared if you step in meanwhile.
    firing: Option<(ThreadId, Option<ThreadId>)>,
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
            Rc::new(|thread_id, unattended, cx| {
                cx.spawn(async move |cx| {
                    crate::thread_control::send_to_thread(thread_id, unattended, cx).await
                })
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
                let rows = cx
                    .background_spawn(async move { anyhow::Ok((db.list()?, db.list_schedules()?)) })
                    .await;
                let (rows, schedules) = match rows {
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
                            retry_at: None,
                        });
                    }
                    for (id, thread_id, message, first, repeat, next_at, attempts, paused, note) in
                        schedules
                    {
                        let Ok(first) = first.parse() else {
                            log::error!("ignoring a scheduled message with a bad time: {first}");
                            continue;
                        };
                        this.schedules.entry(id).or_insert(Scheduled {
                            thread_id,
                            message,
                            first,
                            repeat: Repeat::from_stored(repeat),
                            next_at: next_at.and_then(|next| Timestamp::from_second(next).ok()),
                            attempts,
                            paused,
                            note,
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
            schedules: HashMap::new(),
            not_before: HashMap::new(),
            running: HashMap::new(),
            blocked_until: None,
            zone: TimeZone::system(),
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

    /// Whether a send being opened for this thread is still wanted.
    pub fn is_firing(&self, thread_id: ThreadId) -> bool {
        self.firing.is_some_and(|(firing, _)| firing == thread_id)
    }

    /// The scheduled messages, soonest first.
    pub fn schedules(&self) -> Vec<(ThreadId, Scheduled)> {
        let mut schedules: Vec<_> = self
            .schedules
            .iter()
            .map(|(id, scheduled)| (*id, scheduled.clone()))
            .collect();
        schedules.sort_by_key(|(_, scheduled)| {
            (
                scheduled.next_at.is_none(),
                scheduled.next_at,
                scheduled.first,
            )
        });
        schedules
    }

    pub fn zone(&self) -> &TimeZone {
        &self.zone
    }

    pub fn schedule(
        &mut self,
        thread_id: ThreadId,
        message: &str,
        first: civil::DateTime,
        repeat: Repeat,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let message = message.trim();
        anyhow::ensure!(!message.is_empty(), "Write a message to send");
        let earliest = self.now().checked_sub(SignedDuration::from_secs(60))?;
        let next_at = repeat
            .next(first, earliest, &self.zone)
            .context("That time has passed")?;
        self.save_schedule(
            ThreadId::new(),
            Scheduled {
                thread_id,
                message: message.to_string(),
                first,
                repeat,
                next_at: Some(next_at),
                attempts: 0,
                paused: false,
                note: None,
            },
            cx,
        );
        Ok(())
    }

    fn save_schedule(&mut self, id: ThreadId, scheduled: Scheduled, cx: &mut Context<Self>) {
        let row = (
            id,
            scheduled.thread_id,
            scheduled.message.clone(),
            scheduled.first.to_string(),
            scheduled.repeat as i64,
            scheduled.next_at.map(|next| next.as_second()),
            scheduled.attempts,
            scheduled.paused,
            scheduled.note.clone(),
        );
        self.schedules.insert(id, scheduled);
        let db = ScheduledRunsDb(self.db.0.clone());
        cx.spawn(async move |_, _| db.save_schedule(row).await)
            .detach_and_log_err(cx);
        cx.notify();
    }

    fn change_schedule(
        &mut self,
        id: ThreadId,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut Scheduled),
    ) {
        if let Some(mut scheduled) = self.schedules.get(&id).cloned() {
            change(&mut scheduled);
            self.save_schedule(id, scheduled, cx);
        }
    }

    pub fn set_paused(&mut self, id: ThreadId, paused: bool, cx: &mut Context<Self>) {
        self.stop_firing_schedule(id);
        let now = self.now();
        let zone = self.zone.clone();
        self.change_schedule(id, cx, |scheduled| {
            scheduled.paused = paused;
            if !paused {
                scheduled.attempts = 0;
                scheduled.note = None;
                // Runs missed while paused are not made up.
                if scheduled.repeat != Repeat::Once {
                    scheduled.next_at = scheduled.repeat.next(scheduled.first, now, &zone);
                }
            }
        });
    }

    pub fn delete(&mut self, id: ThreadId, cx: &mut Context<Self>) {
        self.stop_firing_schedule(id);
        self.running.retain(|_, running| *running != id);
        self.not_before.remove(&id);
        if self.schedules.remove(&id).is_some() {
            let db = ScheduledRunsDb(self.db.0.clone());
            cx.spawn(async move |_, _| db.delete_schedule(id).await)
                .detach_and_log_err(cx);
            cx.notify();
        }
    }

    fn stop_firing_schedule(&mut self, id: ThreadId) {
        if self.firing.is_some_and(|(_, firing)| firing == Some(id)) {
            self.firing = None;
        }
    }

    pub fn firing(&self) -> Option<(ThreadId, Option<ThreadId>)> {
        self.firing
    }

    /// The message that was being opened has been sent.
    pub fn sent_as(&mut self, firing: Option<(ThreadId, Option<ThreadId>)>) {
        if let Some((thread_id, Some(id))) = firing {
            self.running.insert(thread_id, id);
        }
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
        if self.is_firing(thread_id) {
            self.firing = None;
        }
    }

    /// A message was sent, the turn was cancelled or the resume was dismissed:
    /// whatever was waiting for this thread is no longer wanted.
    pub fn interrupted(&mut self, thread_id: ThreadId, cx: &mut Context<Self>) {
        self.stop_firing(thread_id);
        self.running.remove(&thread_id);
        self.change(thread_id, cx, |resume| {
            resume.reset_at = None;
            resume.needs_you = None;
        });
    }

    /// The waiting resume cannot go out without you.
    pub fn needs_you(&mut self, thread_id: ThreadId, reason: &str, cx: &mut Context<Self>) {
        self.change(thread_id, cx, |resume| {
            resume.reset_at = None;
            resume.needs_you = Some(reason.to_string());
        });
    }

    pub fn turn_succeeded(&mut self, thread_id: ThreadId, cx: &mut Context<Self>) {
        if let Some(id) = self.running.remove(&thread_id) {
            if self
                .schedules
                .get(&id)
                .is_some_and(|scheduled| scheduled.repeat == Repeat::Once)
            {
                self.delete(id, cx);
            } else {
                self.change_schedule(id, cx, |scheduled| {
                    scheduled.attempts = 0;
                    scheduled.note = None;
                });
            }
        }
        self.change(thread_id, cx, |resume| resume.attempts = 0);
    }

    /// A turn failed. `reset_at` is set when it was a limit that says when it lifts.
    pub fn turn_failed(
        &mut self,
        thread_id: ThreadId,
        reset_at: Option<Timestamp>,
        cx: &mut Context<Self>,
    ) {
        if reset_at.is_some() {
            self.blocked_until = reset_at;
        }
        let scheduled = self.running.remove(&thread_id);
        if let Some(id) = scheduled {
            self.schedule_failed(id, reset_at, cx);
        }
        let reset_at = reset_at.map(|reset_at| reset_at.as_second());
        let last_queued = self.resumes.values().map(|resume| resume.queued).max();
        self.change(thread_id, cx, |resume| {
            // A thread that is already waiting keeps its place.
            if resume.reset_at.is_none() && reset_at.is_some() {
                resume.queued = last_queued.unwrap_or(0) + 1;
            }
            // The scheduled message is tried again itself, so nothing else is sent.
            if scheduled.is_some() {
                resume.reset_at = None;
            } else if resume.enabled && resume.attempts >= MAX_ATTEMPTS {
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

    fn schedule_failed(
        &mut self,
        id: ThreadId,
        reset_at: Option<Timestamp>,
        cx: &mut Context<Self>,
    ) {
        let retry_at = reset_at.and_then(|reset| {
            reset
                .checked_add(SignedDuration::from_secs(AFTER_RESET_SECONDS))
                .ok()
        });
        self.change_schedule(id, cx, |scheduled| {
            scheduled.attempts += 1;
            if scheduled.attempts >= MAX_ATTEMPTS {
                scheduled.paused = true;
                scheduled.note = Some(format!("Paused after {MAX_ATTEMPTS} failed runs"));
                scheduled.next_at = retry_at.or(scheduled.next_at);
            } else if let Some(retry_at) = retry_at {
                scheduled.next_at = Some(retry_at);
                scheduled.note = Some("Waiting for the usage limit to reset".to_string());
            } else {
                scheduled.note = Some("The last run failed; open the thread".to_string());
            }
        });
    }

    fn tick(&mut self, cx: &mut Context<Self>) {
        let now = self.now();
        if self.firing.is_some() || self.next_send_at.is_some_and(|next| now < next) {
            return;
        }
        // The stored reset times still say there is a limit after a restart.
        let blocked = self
            .resumes
            .values()
            .filter_map(|resume| Timestamp::from_second(resume.reset_at?).ok())
            .chain(self.blocked_until)
            .any(|until| {
                until
                    .checked_add(SignedDuration::from_secs(AFTER_RESET_SECONDS))
                    .is_ok_and(|until| now < until)
            });
        let resumes = self.resumes.iter().filter_map(|(thread_id, resume)| {
            Some((resume.due_at()?, resume.queued, *thread_id, None))
        });
        let schedules = self
            .schedules
            .iter()
            .filter(|(id, scheduled)| {
                !(blocked && may_be_claude(scheduled.thread_id, cx))
                    && !scheduled.paused
                    && self.not_before.get(id).is_none_or(|time| now >= *time)
            })
            .filter_map(|(id, scheduled)| {
                Some((scheduled.next_at?, 0, scheduled.thread_id, Some(*id)))
            });
        // Resumes go first: a scheduled message would cancel its thread's resume.
        let Some((_, _, thread_id, schedule)) = resumes
            .chain(schedules)
            .filter(|(due_at, ..)| *due_at <= now)
            .min_by_key(|(due_at, queued, _, schedule)| (schedule.is_some(), *due_at, *queued))
        else {
            return;
        };

        let previous_send_at = self.next_send_at;
        self.next_send_at = now.checked_add(SignedDuration::from_secs(GAP_SECONDS)).ok();
        self.firing = Some((thread_id, schedule));
        let reset_at = self.resume(thread_id).reset_at;
        let scheduled = schedule.and_then(|id| self.schedules.get(&id).cloned());
        // Moved on before sending, so that a crash cannot send it twice.
        match schedule {
            None => self.change(thread_id, cx, |resume| {
                resume.reset_at = None;
                resume.attempts += 1;
            }),
            Some(id) => {
                let zone = self.zone.clone();
                self.change_schedule(id, cx, |scheduled| {
                    scheduled.next_at = match scheduled.repeat {
                        Repeat::Once => None,
                        repeat => repeat.next(scheduled.first, now, &zone),
                    };
                });
            }
        }
        let unattended = scheduled.as_ref().map_or(Unattended::Resume, |scheduled| {
            Unattended::Scheduled(scheduled.message.clone())
        });
        let send = (self.send)(thread_id, unattended, &mut cx.to_async());
        let timeout = cx.background_executor().timer(SEND_TIMEOUT);
        cx.spawn(async move |this, cx| {
            let result = match futures::future::select(send, timeout).await {
                futures::future::Either::Left((result, _)) => result,
                futures::future::Either::Right(_) => Err(anyhow::anyhow!(
                    "the send did not finish within {SEND_TIMEOUT:?}"
                )),
            };
            this.update(cx, |this, cx| {
                // Sending clears `firing`, so a send is never undone.
                let still_wanted = this.firing == Some((thread_id, schedule));
                if still_wanted {
                    this.firing = None;
                }
                if let Err(error) = &result {
                    log::warn!("could not send a scheduled message: {error:#}");
                }
                if !still_wanted {
                    return;
                }
                let Some((id, scheduled)) = schedule.zip(scheduled) else {
                    match result {
                        Ok(Outcome::Busy) => {
                            // Waiting is not an attempt, and must not hold up other threads.
                            this.next_send_at = previous_send_at;
                            let retry_at = now.as_second().saturating_add(GAP_SECONDS);
                            // A limit may have been hit while the thread was being opened.
                            let blocked_until = this.blocked_until.map(|until| until.as_second());
                            this.change(thread_id, cx, |resume| {
                                resume.attempts = (resume.attempts - 1).max(0);
                                if resume.needs_you.is_none() {
                                    resume.reset_at = reset_at.max(blocked_until);
                                    resume.retry_at = Some(retry_at);
                                }
                            });
                        }
                        Err(error) => this.change(thread_id, cx, |resume| {
                            if resume.attempts >= MAX_ATTEMPTS {
                                resume.needs_you = Some(format!("Could not resume: {error:#}"));
                            } else {
                                resume.reset_at = reset_at;
                            }
                        }),
                        Ok(Outcome::Sent | Outcome::Gone) => {}
                    }
                    return;
                };
                match result {
                    Ok(Outcome::Sent) => {}
                    Ok(Outcome::Busy) => {
                        if let Ok(time) = now.checked_add(SignedDuration::from_secs(GAP_SECONDS)) {
                            this.not_before.insert(id, time);
                        }
                        this.next_send_at = previous_send_at;
                        this.change_schedule(id, cx, |current| current.next_at = scheduled.next_at);
                    }
                    Ok(Outcome::Gone) => this.change_schedule(id, cx, |current| {
                        current.paused = true;
                        current.note = Some("The thread is archived or deleted".to_string());
                        current.next_at = scheduled.next_at;
                    }),
                    Err(error) => this.change_schedule(id, cx, |current| {
                        current.attempts += 1;
                        current.next_at = scheduled.next_at;
                        current.note = Some(format!("Could not send: {error:#}"));
                        current.paused = current.attempts >= MAX_ATTEMPTS;
                    }),
                }
            })
        })
        .detach_and_log_err(cx);
    }
}

/// Whether a Claude limit could stop this thread. Unknown threads count.
fn may_be_claude(thread_id: ThreadId, cx: &App) -> bool {
    ThreadMetadataStore::try_global(cx)
        .and_then(|store| {
            let metadata = store.read(cx).entry(thread_id)?;
            Some(metadata.agent_id.as_ref() == agent_servers::CLAUDE_AGENT_ID)
        })
        .unwrap_or(true)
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
    let today = now.to_zoned_datetime(zone.clone()).date();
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
        let ambiguous = zone.to_ambiguous_zoned_datetime(date.to_datetime(time));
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
    let time = time.to_zoned_datetime(zone.clone());
    let format = if time.date() == now.to_zoned_datetime(zone).date() {
        "%H:%M"
    } else {
        "%a %-d %b, %H:%M"
    };
    jiff::fmt::strtime::format(format, &time).context("formatting a time")
}

#[cfg(test)]
impl ScheduledRuns {
    pub(crate) fn start_firing(&mut self, thread_id: ThreadId) {
        self.firing = Some((thread_id, None));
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

    /// How the harness answers a send.
    #[derive(Clone, Copy)]
    enum Reply {
        Sent,
        Busy,
        Gone,
        Failed,
        /// The next send never returns, then the replies go back to `Sent`.
        Hangs,
    }

    struct Harness {
        runs: Entity<ScheduledRuns>,
        now: Rc<Cell<Timestamp>>,
        sent: Rc<RefCell<Vec<ThreadId>>>,
        reply: Rc<Cell<Reply>>,
    }

    impl Harness {
        fn new(cx: &mut TestAppContext) -> Self {
            let now = Rc::new(Cell::new(at("2026-01-10T18:00:00Z")));
            let sent = Rc::new(RefCell::new(Vec::new()));
            let reply = Rc::new(Cell::new(Reply::Sent));
            let runs = cx.new(|cx| {
                let clock = now.clone();
                let sent = sent.clone();
                let reply = reply.clone();
                let mut runs = ScheduledRuns::new(
                    open_db(cx),
                    Rc::new(move || clock.get()),
                    Rc::new(move |thread_id, _, cx| match reply.get() {
                        Reply::Sent => {
                            sent.borrow_mut().push(thread_id);
                            Task::ready(Ok(Outcome::Sent))
                        }
                        Reply::Busy => Task::ready(Ok(Outcome::Busy)),
                        Reply::Gone => Task::ready(Ok(Outcome::Gone)),
                        Reply::Failed => Task::ready(Err(anyhow::anyhow!("the thread refused"))),
                        Reply::Hangs => {
                            reply.set(Reply::Sent);
                            cx.spawn(async move |_| std::future::pending::<Result<Outcome>>().await)
                        }
                    }),
                    cx,
                );
                runs.zone = TimeZone::get("Europe/London").expect("a time zone");
                runs
            });
            cx.run_until_parked();
            Self {
                runs,
                now,
                sent,
                reply,
            }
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

    #[gpui::test]
    async fn scenario_a_busy_thread_is_tried_again_without_using_up_an_attempt(
        cx: &mut TestAppContext,
    ) {
        let harness = Harness::new(cx);
        let thread = harness.stopped(100, cx);
        harness.reply.set(Reply::Busy);
        harness.pass(3600, cx);
        for _ in 0..MAX_ATTEMPTS + 1 {
            harness.pass(GAP_SECONDS, cx);
        }
        assert_eq!(harness.sent(), []);
        let resume = harness.runs.read_with(cx, |runs, _| runs.resume(thread));
        assert_eq!(
            resume.due_at(),
            harness
                .now
                .get()
                .checked_add(SignedDuration::from_secs(GAP_SECONDS))
                .ok()
        );
        assert_eq!(resume.attempts, 0);
        harness.reply.set(Reply::Sent);
        harness.pass(GAP_SECONDS - 1, cx);
        assert_eq!(harness.sent(), []);
        harness.pass(1, cx);
        assert_eq!(harness.sent(), [thread]);
        let resume = harness.runs.read_with(cx, |runs, _| runs.resume(thread));
        assert_eq!(resume.attempts, 1);
        assert_eq!(resume.needs_you, None);
    }

    #[gpui::test]
    async fn scenario_a_busy_thread_does_not_hold_up_the_others(cx: &mut TestAppContext) {
        let harness = Harness::new(cx);
        let busy = harness.stopped(100, cx);
        let free = harness.stopped(200, cx);
        harness.reply.set(Reply::Busy);
        harness.pass(3600, cx);
        harness.reply.set(Reply::Sent);
        harness.pass(1, cx);
        assert_eq!(harness.sent(), [free]);
        harness.pass(GAP_SECONDS, cx);
        assert_eq!(harness.sent(), [free, busy]);
    }

    fn local(text: &str) -> civil::DateTime {
        text.parse().expect("a date and time")
    }

    #[test]
    fn repeats_keep_their_time_of_day() {
        let zone = TimeZone::get("Europe/London").expect("a time zone");
        let next = |repeat: Repeat, after: &str| {
            repeat
                .next(local("2026-03-27T09:00"), at(after), &zone)
                .map(|time| time.to_string())
        };
        // Friday 27 March; the clocks go forward on Sunday.
        assert_eq!(
            next(Repeat::Daily, "2026-03-28T10:00:00Z").as_deref(),
            Some("2026-03-29T08:00:00Z")
        );
        assert_eq!(
            next(Repeat::Weekdays, "2026-03-27T10:00:00Z").as_deref(),
            Some("2026-03-30T08:00:00Z")
        );
        assert_eq!(
            next(Repeat::Weekly, "2026-03-27T10:00:00Z").as_deref(),
            Some("2026-04-03T08:00:00Z")
        );
        assert_eq!(next(Repeat::Once, "2026-03-27T10:00:00Z"), None);
        // Before the first run, nothing earlier is invented.
        assert_eq!(
            next(Repeat::Daily, "2026-03-01T00:00:00Z").as_deref(),
            Some("2026-03-27T09:00:00Z")
        );
    }

    #[test]
    fn times_are_read_as_today_tomorrow_or_a_date() {
        let zone = TimeZone::get("Europe/London").expect("a time zone");
        let when = |text: &str| parse_when(text, at("2026-01-10T18:00:30Z"), &zone);
        assert_eq!(when("18:00"), Some(local("2026-01-10T18:00")));
        assert_eq!(when("9:30"), Some(local("2026-01-11T09:30")));
        assert_eq!(when("2026-02-01 07:05"), Some(local("2026-02-01T07:05")));
        for bad in ["", "soon", "25:00", "2026-02-30 09:00"] {
            assert_eq!(when(bad), None, "{bad}");
        }
    }

    impl Harness {
        /// A message due at 19:00, an hour after the harness starts.
        fn scheduled(&self, repeat: Repeat, cx: &mut TestAppContext) -> (ThreadId, ThreadId) {
            let thread_id = ThreadId::new();
            self.runs.update(cx, |runs, cx| {
                runs.schedule(thread_id, "go", local("2026-01-10T19:00"), repeat, cx)
                    .expect("a valid schedule");
            });
            let id = self.runs.read_with(cx, |runs, _| {
                runs.schedules()
                    .into_iter()
                    .find(|(_, scheduled)| scheduled.thread_id == thread_id)
                    .expect("it was added")
                    .0
            });
            (id, thread_id)
        }

        fn next_at(&self, id: ThreadId, cx: &mut TestAppContext) -> Option<Timestamp> {
            self.runs
                .read_with(cx, |runs, _| runs.schedules.get(&id)?.next_at)
        }
    }

    #[gpui::test]
    async fn missed_runs_happen_once(cx: &mut TestAppContext) {
        let before = Harness::new(cx);
        let (id, thread) = before.scheduled(Repeat::Daily, cx);
        cx.run_until_parked();
        before.runs.update(cx, |runs, _| runs.schedules.clear());

        let after = Harness::new(cx);
        after.pass(5 * 86_400, cx);
        after.pass(GAP_SECONDS, cx);
        after.pass(GAP_SECONDS, cx);
        assert_eq!(after.sent(), [thread]);
        assert_eq!(after.next_at(id, cx), Some(at("2026-01-15T19:00:00Z")));
    }

    #[gpui::test]
    async fn a_busy_thread_is_waited_for_and_can_be_paused_or_deleted(cx: &mut TestAppContext) {
        let harness = Harness::new(cx);
        let (first, thread) = harness.scheduled(Repeat::Once, cx);
        let (second, _) = harness.scheduled(Repeat::Once, cx);
        harness.reply.set(Reply::Busy);
        harness.pass(3600, cx);
        harness.pass(GAP_SECONDS, cx);
        assert_eq!(harness.sent(), []);
        harness.runs.update(cx, |runs, cx| {
            runs.set_paused(second, true, cx);
        });
        harness.reply.set(Reply::Sent);
        harness.pass(GAP_SECONDS, cx);
        harness.pass(GAP_SECONDS, cx);
        assert_eq!(harness.sent(), [thread]);
        harness.runs.update(cx, |runs, cx| {
            runs.delete(first, cx);
            runs.delete(second, cx);
        });
        harness.pass(86_400, cx);
        assert_eq!(harness.sent(), [thread]);
    }

    #[gpui::test]
    async fn a_scheduled_message_to_an_archived_thread_is_paused(cx: &mut TestAppContext) {
        let harness = Harness::new(cx);
        harness.reply.set(Reply::Gone);
        let (id, _) = harness.scheduled(Repeat::Once, cx);
        harness.pass(3600, cx);
        harness.pass(GAP_SECONDS, cx);
        harness.runs.read_with(cx, |runs, _| {
            let scheduled = runs.schedules.get(&id).expect("kept, with a note");
            assert!(scheduled.paused);
            assert_eq!(
                scheduled.note.as_deref(),
                Some("The thread is archived or deleted")
            );
        });
        harness.reply.set(Reply::Sent);
        harness.pass(86_400, cx);
        assert_eq!(harness.sent(), []);
    }

    #[gpui::test]
    async fn a_scheduled_message_that_fails_is_retried_then_paused(cx: &mut TestAppContext) {
        let harness = Harness::new(cx);
        harness.reply.set(Reply::Failed);
        let (id, _) = harness.scheduled(Repeat::Once, cx);
        harness.pass(3600, cx);
        harness.runs.read_with(cx, |runs, _| {
            let scheduled = runs.schedules.get(&id).expect("kept, with a note");
            assert_eq!(scheduled.attempts, 1);
            assert!(!scheduled.paused);
            assert_eq!(
                scheduled.note.as_deref(),
                Some("Could not send: the thread refused")
            );
        });
        // Each failure is tried again after the gap, until it is paused.
        for _ in 1..MAX_ATTEMPTS {
            harness.pass(GAP_SECONDS, cx);
        }
        harness.runs.read_with(cx, |runs, _| {
            let scheduled = runs.schedules.get(&id).expect("kept, with a note");
            assert_eq!(scheduled.attempts, MAX_ATTEMPTS);
            assert!(scheduled.paused);
        });
        harness.reply.set(Reply::Sent);
        harness.pass(86_400, cx);
        assert_eq!(harness.sent(), []);
    }

    #[gpui::test]
    async fn a_send_that_never_returns_is_given_up_on(cx: &mut TestAppContext) {
        let harness = Harness::new(cx);
        harness.reply.set(Reply::Hangs);
        let (id, _) = harness.scheduled(Repeat::Once, cx);
        harness.pass(3600, cx);
        assert_eq!(harness.sent(), []);
        // Due while the first send is stuck, so it must not wait on that send for ever.
        let (_, later) = harness.scheduled(Repeat::Once, cx);
        for _ in 0..(SEND_TIMEOUT.as_secs() / TICK.as_secs()) + 2 {
            harness.pass(0, cx);
        }
        assert_eq!(harness.sent(), []);
        harness.runs.read_with(cx, |runs, _| {
            let scheduled = runs.schedules.get(&id).expect("still scheduled");
            assert_eq!(scheduled.attempts, 1);
            assert!(scheduled.note.is_some());
        });
        harness.pass(GAP_SECONDS, cx);
        harness.pass(GAP_SECONDS, cx);
        let sent = harness.sent();
        assert_eq!(sent.len(), 2);
        assert!(sent.contains(&later));
    }

    #[gpui::test]
    async fn a_scheduled_run_waits_out_a_limit_and_gives_up(cx: &mut TestAppContext) {
        let harness = Harness::new(cx);
        let (id, thread) = harness.scheduled(Repeat::Once, cx);
        harness
            .runs
            .update(cx, |runs, cx| runs.set_enabled(thread, true, cx));
        harness.pass(3600, cx);
        for attempt in 1..=10 {
            // What the thread view does around the send and its failure.
            let reset = harness
                .now
                .get()
                .checked_add(SignedDuration::from_secs(1000));
            harness.runs.update(cx, |runs, cx| {
                runs.running.insert(thread, id);
                runs.turn_failed(thread, reset.ok(), cx);
            });
            if attempt < MAX_ATTEMPTS {
                let sent = harness.sent().len();
                harness.pass(900, cx);
                assert_eq!(harness.sent().len(), sent);
                harness.pass(200, cx);
                assert_eq!(harness.sent().len(), sent + 1);
            } else {
                break;
            }
        }
        harness.pass(86_400, cx);
        assert_eq!(harness.sent().len() as i64, MAX_ATTEMPTS);
        harness.runs.read_with(cx, |runs, _| {
            assert!(
                runs.schedules
                    .get(&id)
                    .is_some_and(|scheduled| scheduled.paused)
            );
            // Only the scheduled message is retried, not a resume as well.
            assert_eq!(runs.resume(thread).due_at(), None);
        });
    }

    #[gpui::test]
    async fn a_scheduled_message_waits_behind_a_resume(cx: &mut TestAppContext) {
        let before = Harness::new(cx);
        let (_, thread) = before.scheduled(Repeat::Once, cx);
        // Lifts at 19:30, after the message was due.
        let reset_at = before
            .now
            .get()
            .checked_add(SignedDuration::from_secs(5400));
        before.runs.update(cx, |runs, cx| {
            runs.set_enabled(thread, true, cx);
            runs.turn_failed(thread, reset_at.ok(), cx);
        });
        cx.run_until_parked();
        before.runs.update(cx, |runs, _| {
            runs.resumes.clear();
            runs.schedules.clear();
        });

        // After a restart the limit is only known from the stored resume.
        let after = Harness::new(cx);
        after.pass(3600, cx);
        assert_eq!(after.sent(), []);
        after.pass(1800 + AFTER_RESET_SECONDS, cx);
        assert_eq!(after.sent(), [thread]);
        // The resume went, and left the schedule to follow it.
        after.runs.read_with(cx, |runs, _| {
            assert_eq!(runs.resume(thread).due_at(), None);
            assert!(runs.schedules().iter().any(|(_, s)| s.next_at.is_some()));
        });
        after.pass(GAP_SECONDS, cx);
        assert_eq!(after.sent(), [thread, thread]);
    }

    #[gpui::test]
    async fn resumes_keep_their_order_and_go_before_schedules_after_a_restart(
        cx: &mut TestAppContext,
    ) {
        let before = Harness::new(cx);
        // Due before any of the resumes.
        let (_, scheduled) = before.scheduled(Repeat::Once, cx);
        let mut expected: Vec<ThreadId> = (0..3).map(|_| before.stopped(5400, cx)).collect();
        cx.run_until_parked();
        before.runs.update(cx, |runs, _| {
            runs.resumes.clear();
            runs.schedules.clear();
        });

        let after = Harness::new(cx);
        after.pass(86_400, cx);
        for _ in 0..expected.len() {
            after.pass(GAP_SECONDS, cx);
        }
        expected.push(scheduled);
        assert_eq!(after.sent(), expected);
    }
}
