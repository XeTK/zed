//! Which thread started which. Kept in its own database domain, apart from
//! upstream's `ThreadMetadataDb`, so upstream migrations stay untouched.

use std::collections::HashMap;

use db::{
    sqlez::{domain::Domain, thread_safe_connection::ThreadSafeConnection},
    sqlez_macros::sql,
};
use gpui::{App, AppContext as _, Context, Entity, Global, Task, TaskExt as _};

use crate::thread_metadata_store::{ThreadId, ThreadMetadataStore};

pub struct ThreadLineageDb(ThreadSafeConnection);

impl Domain for ThreadLineageDb {
    const NAME: &str = stringify!(ThreadLineageDb);

    const MIGRATIONS: &[&str] = &[
        sql!(
            CREATE TABLE thread_parents (
                thread_id BLOB PRIMARY KEY,
                parent_thread_id BLOB NOT NULL
            ) STRICT;
        ),
        sql!(
            CREATE TABLE orchestrated_threads (
                overseer_thread_id BLOB NOT NULL,
                thread_id BLOB NOT NULL,
                started INTEGER NOT NULL,
                claimed INTEGER NOT NULL,
                last_message TEXT,
                PRIMARY KEY (overseer_thread_id, thread_id)
            ) STRICT;
        ),
    ];
}

db::static_connection!(ThreadLineageDb, []);

/// What the overseer did to a thread.
pub enum Driven {
    Started(Option<String>),
    Claimed,
    Messaged(Option<String>),
}

/// A thread the overseer started, claimed or messaged.
#[derive(Clone, Debug, PartialEq)]
pub struct Orchestrated {
    pub thread_id: ThreadId,
    /// False for a thread that existed before the overseer acted on it.
    pub started: bool,
    pub claimed: bool,
    pub last_message: Option<String>,
}

type OrchestratedRow = (ThreadId, ThreadId, bool, bool, Option<String>);

impl ThreadLineageDb {
    fn list(&self) -> anyhow::Result<Vec<(ThreadId, ThreadId)>> {
        self.select::<(ThreadId, ThreadId)>(
            "SELECT thread_id, parent_thread_id FROM thread_parents",
        )?()
    }

    fn list_orchestrated(&self) -> anyhow::Result<Vec<OrchestratedRow>> {
        self.select::<OrchestratedRow>(
            "SELECT overseer_thread_id, thread_id, started, claimed, last_message \
             FROM orchestrated_threads",
        )?()
    }

    async fn save_orchestrated(&self, row: OrchestratedRow) -> anyhow::Result<()> {
        self.write(move |connection| {
            connection.exec_bound::<OrchestratedRow>(
                "INSERT OR REPLACE INTO orchestrated_threads\
                 (overseer_thread_id, thread_id, started, claimed, last_message) \
                 VALUES (?, ?, ?, ?, ?)",
            )?(row)
        })
        .await
    }

    async fn save(&self, thread_id: ThreadId, parent_thread_id: ThreadId) -> anyhow::Result<()> {
        self.write(move |connection| {
            connection.exec_bound::<(ThreadId, ThreadId)>(
                "INSERT OR REPLACE INTO thread_parents(thread_id, parent_thread_id) VALUES (?, ?)",
            )?((thread_id, parent_thread_id))
        })
        .await
    }
}

struct GlobalThreadLineage(Entity<ThreadLineage>);
impl Global for GlobalThreadLineage {}

pub struct ThreadLineage {
    db: ThreadLineageDb,
    parents: HashMap<ThreadId, ThreadId>,
    orchestrated: HashMap<ThreadId, Vec<Orchestrated>>,
    _load: Task<()>,
}

pub fn init(cx: &mut App) {
    if cx.has_global::<GlobalThreadLineage>() {
        return;
    }
    let lineage = cx.new(|cx| ThreadLineage::new(open_db(cx), cx));
    cx.set_global(GlobalThreadLineage(lineage));
}

#[cfg(not(any(test, feature = "test-support")))]
fn open_db(cx: &App) -> ThreadLineageDb {
    ThreadLineageDb::global(cx)
}

#[cfg(any(test, feature = "test-support"))]
fn open_db(_cx: &App) -> ThreadLineageDb {
    let thread = std::thread::current();
    let db_name = format!(
        "THREAD_LINEAGE_DB_{}",
        thread.name().unwrap_or("unknown_test")
    );
    ThreadLineageDb(gpui::block_on(db::open_test_db::<ThreadLineageDb>(
        &db_name,
    )))
}

/// Links `thread_id` to the thread whose session is `parent_session_id`.
/// Parents without sidebar metadata (e.g. `spawn_agent` subagents) are not
/// recorded, so the new thread becomes a workflow root.
pub fn record_parent_session(
    thread_id: ThreadId,
    parent_session_id: &agent_client_protocol::v2::schema::SessionId,
    cx: &mut App,
) {
    let Some(lineage) = ThreadLineage::try_global(cx) else {
        return;
    };
    let Some(parent_thread_id) = ThreadMetadataStore::try_global(cx).and_then(|store| {
        store
            .read(cx)
            .entry_by_session(parent_session_id)
            .map(|metadata| metadata.thread_id)
    }) else {
        log::info!("create_thread parent {parent_session_id} has no thread metadata");
        return;
    };
    lineage.update(cx, |lineage, cx| {
        lineage.set_parent(thread_id, parent_thread_id, cx)
    });
}

impl ThreadLineage {
    fn new(db: ThreadLineageDb, cx: &mut Context<Self>) -> Self {
        let load = cx.spawn({
            let db = ThreadLineageDb(db.0.clone());
            async move |this, cx| {
                let rows = cx.background_spawn(async move {
                    anyhow::Ok((db.list()?, db.list_orchestrated()?))
                });
                let (rows, orchestrated) = match rows.await {
                    Ok(rows) => rows,
                    Err(error) => {
                        log::error!("failed to load thread lineage: {error:#}");
                        return;
                    }
                };
                this.update(cx, |this, cx| {
                    for (thread_id, parent_thread_id) in rows {
                        // A parent set while loading is newer than the stored one.
                        this.parents.entry(thread_id).or_insert(parent_thread_id);
                    }
                    for (overseer, thread_id, started, claimed, last_message) in orchestrated {
                        let threads = this.orchestrated.entry(overseer).or_default();
                        if !threads.iter().any(|thread| thread.thread_id == thread_id) {
                            threads.push(Orchestrated {
                                thread_id,
                                started,
                                claimed,
                                last_message,
                            });
                        }
                    }
                    cx.notify();
                })
                .ok();
            }
        });
        Self {
            db,
            parents: HashMap::new(),
            orchestrated: HashMap::new(),
            _load: load,
        }
    }

    pub fn try_global(cx: &App) -> Option<Entity<Self>> {
        cx.try_global::<GlobalThreadLineage>()
            .map(|global| global.0.clone())
    }

    pub fn parent(&self, thread_id: ThreadId) -> Option<ThreadId> {
        self.parents.get(&thread_id).copied()
    }

    pub fn children(&self, thread_id: ThreadId) -> Vec<ThreadId> {
        self.parents
            .iter()
            .filter(|(_, parent)| **parent == thread_id)
            .map(|(child, _)| *child)
            .collect()
    }

    pub fn orchestrated(&self, overseer: ThreadId) -> Vec<Orchestrated> {
        self.orchestrated
            .get(&overseer)
            .cloned()
            .unwrap_or_default()
    }

    pub fn record_orchestrated(
        &mut self,
        overseer: ThreadId,
        thread_id: ThreadId,
        driven: Driven,
        cx: &mut Context<Self>,
    ) {
        if overseer == thread_id {
            return;
        }
        let threads = self.orchestrated.entry(overseer).or_default();
        let found = threads
            .iter()
            .position(|thread| thread.thread_id == thread_id);
        let index = found.unwrap_or_else(|| {
            threads.push(Orchestrated {
                thread_id,
                started: false,
                claimed: false,
                last_message: None,
            });
            threads.len() - 1
        });
        let Some(thread) = threads.get_mut(index) else {
            return;
        };
        let before = thread.clone();
        match driven {
            Driven::Started(message) => {
                thread.started = true;
                thread.last_message = message.or(thread.last_message.take());
            }
            Driven::Claimed => thread.claimed = true,
            Driven::Messaged(message) => {
                thread.last_message = message.or(thread.last_message.take());
            }
        }
        if found.is_some() && *thread == before {
            return;
        }
        let row = (
            overseer,
            thread_id,
            thread.started,
            thread.claimed,
            thread.last_message.clone(),
        );
        let db = ThreadLineageDb(self.db.0.clone());
        cx.background_spawn(async move { db.save_orchestrated(row).await })
            .detach_and_log_err(cx);
        cx.notify();
    }

    pub fn set_parent(
        &mut self,
        thread_id: ThreadId,
        parent_thread_id: ThreadId,
        cx: &mut Context<Self>,
    ) {
        if thread_id == parent_thread_id {
            log::warn!("ignoring a thread recorded as its own parent");
            return;
        }
        self.parents.insert(thread_id, parent_thread_id);
        let db = ThreadLineageDb(self.db.0.clone());
        cx.background_spawn(async move { db.save(thread_id, parent_thread_id).await })
            .detach_and_log_err(cx);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;

    #[gpui::test]
    async fn scenario_a_thread_remembers_the_thread_that_started_it(cx: &mut TestAppContext) {
        cx.update(init);
        let (parent, child, grandchild) = (ThreadId::new(), ThreadId::new(), ThreadId::new());
        let lineage = cx
            .update(|cx| ThreadLineage::try_global(cx))
            .expect("lineage is set");
        lineage.update(cx, |lineage, cx| {
            lineage.set_parent(child, parent, cx);
            lineage.set_parent(grandchild, child, cx);
        });
        lineage.read_with(cx, |lineage, _| {
            assert_eq!(lineage.parent(child), Some(parent));
            assert_eq!(lineage.parent(grandchild), Some(child));
            assert_eq!(lineage.parent(parent), None);
            assert_eq!(lineage.children(parent), vec![child]);
        });
    }

    #[gpui::test]
    async fn scenario_lineage_survives_a_restart(cx: &mut TestAppContext) {
        cx.update(init);
        let (parent, child) = (ThreadId::new(), ThreadId::new());
        let lineage = cx
            .update(|cx| ThreadLineage::try_global(cx))
            .expect("lineage is set");
        lineage.update(cx, |lineage, cx| lineage.set_parent(child, parent, cx));
        cx.run_until_parked();

        let reloaded = cx.new(|cx| ThreadLineage::new(open_db(cx), cx));
        cx.run_until_parked();
        reloaded.read_with(cx, |lineage, _| {
            assert_eq!(lineage.parent(child), Some(parent))
        });
    }

    #[gpui::test]
    async fn what_the_overseer_did_is_merged_and_survives_a_restart(cx: &mut TestAppContext) {
        cx.update(init);
        let (overseer, thread_id) = (ThreadId::new(), ThreadId::new());
        let lineage = cx
            .update(|cx| ThreadLineage::try_global(cx))
            .expect("lineage is set");
        for driven in [
            Driven::Messaged(Some("first".into())),
            Driven::Started(None),
            Driven::Claimed,
            Driven::Messaged(Some("second".into())),
            Driven::Messaged(None),
        ] {
            lineage.update(cx, |lineage, cx| {
                lineage.record_orchestrated(overseer, thread_id, driven, cx)
            });
            // Lets each save land before the next one is queued.
            cx.run_until_parked();
        }
        lineage.update(cx, |lineage, cx| {
            lineage.record_orchestrated(overseer, overseer, Driven::Claimed, cx)
        });
        cx.run_until_parked();

        let reloaded = cx.new(|cx| ThreadLineage::new(open_db(cx), cx));
        cx.run_until_parked();
        let expected = vec![Orchestrated {
            thread_id,
            started: true,
            claimed: true,
            last_message: Some("second".into()),
        }];
        for lineage in [lineage, reloaded] {
            lineage.read_with(cx, |lineage, _| {
                assert_eq!(lineage.orchestrated(overseer), expected)
            });
        }
    }

    #[gpui::test]
    async fn scenario_create_thread_records_the_calling_thread_as_the_parent(
        cx: &mut TestAppContext,
    ) {
        use crate::thread_metadata_store::{ThreadMetadata, WorktreePaths};
        use agent_client_protocol::v2::schema::SessionId;

        cx.update(|cx| {
            ThreadMetadataStore::init_global(cx);
            init(cx);
        });
        let parent_session = SessionId::new("parent-session");
        let parent = ThreadId::new();
        let now = chrono::Utc::now();
        cx.update(|cx| {
            ThreadMetadataStore::global(cx).update(cx, |store, cx| {
                store.save(
                    ThreadMetadata {
                        thread_id: parent,
                        session_id: Some(parent_session.clone()),
                        agent_id: agent::ZED_AGENT_ID.clone(),
                        title: None,
                        title_override: None,
                        updated_at: now,
                        created_at: Some(now),
                        interacted_at: None,
                        worktree_paths: WorktreePaths::default(),
                        remote_connection: None,
                        archived: false,
                    },
                    cx,
                )
            })
        });

        let child = ThreadId::new();
        let orphan = ThreadId::new();
        cx.update(|cx| {
            record_parent_session(child, &parent_session, cx);
            record_parent_session(orphan, &SessionId::new("subagent-session"), cx);
        });

        let lineage = cx
            .update(|cx| ThreadLineage::try_global(cx))
            .expect("lineage is set");
        lineage.read_with(cx, |lineage, _| {
            assert_eq!(lineage.parent(child), Some(parent));
            assert_eq!(lineage.parent(orphan), None);
        });
    }

    #[gpui::test]
    async fn a_thread_cannot_be_its_own_parent(cx: &mut TestAppContext) {
        cx.update(init);
        let thread = ThreadId::new();
        let lineage = cx
            .update(|cx| ThreadLineage::try_global(cx))
            .expect("lineage is set");
        lineage.update(cx, |lineage, cx| lineage.set_parent(thread, thread, cx));
        lineage.read_with(cx, |lineage, _| assert_eq!(lineage.parent(thread), None));
    }
}
