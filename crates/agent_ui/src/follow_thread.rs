//! Follow: shows one agent thread and keeps Zed's existing "follow the agent" on the file that
//! thread is working in. Following the overseer follows whichever thread it is driving. Any key or
//! click ends it.

use acp_thread::{AcpThread, AcpThreadEvent, AgentThreadEntry};
use gpui::{
    App, AppContext as _, Context, Entity, Global, MouseDownEvent, Subscription, Window,
    WindowHandle, canvas,
};
use project::AgentLocation;
use ui::{Tooltip, prelude::*};
use util::ResultExt as _;
use workspace::{
    CollaboratorId, HideStatusItem, ItemHandle, MultiWorkspace, StatusItemView, Workspace,
};

use crate::overseer::{OverseerChecks, is_overseer, saved_overseer};
use crate::thread_metadata_store::{ThreadId, ThreadMetadataStore};
use crate::workflow_graph_view::open_thread_in_its_window;
use crate::{AgentPanel, ConversationView, FollowOverseer};

#[derive(Default)]
pub(crate) struct Follow {
    following: Option<Following>,
}

struct Following {
    /// The thread asked for. For the overseer, the one shown is whatever it is driving.
    target: ThreadId,
    window: WindowHandle<MultiWorkspace>,
    shown: ThreadId,
    /// Set once the shown thread has loaded.
    thread: Option<Entity<AcpThread>>,
    _subscriptions: Vec<Subscription>,
}

struct GlobalFollow(Entity<Follow>);
impl Global for GlobalFollow {}

pub(crate) fn init(cx: &mut App) {
    let follow = cx.new(|_| Follow::default());
    cx.set_global(GlobalFollow(follow));

    cx.intercept_keystrokes(|_, _, cx| stop(cx)).detach();

    cx.observe_new(|workspace: &mut Workspace, window, cx| {
        workspace.register_action(|_, _: &FollowOverseer, window, cx| {
            if let Some(overseer) = saved_overseer(cx) {
                start(overseer, window, cx);
            }
        });
        if let Some(window) = window {
            let item = cx.new(FollowStatus::new);
            workspace.status_bar().update(cx, |status_bar, cx| {
                status_bar.add_right_item(item, window, cx)
            });
        }
    })
    .detach();
}

/// The thread being followed and the one on screen for it.
pub(crate) fn following(cx: &App) -> Option<(ThreadId, ThreadId)> {
    let follow = cx.try_global::<GlobalFollow>()?.0.read(cx);
    let following = follow.following.as_ref()?;
    Some((following.target, following.shown))
}

pub(crate) fn start(target: ThreadId, window: &mut Window, cx: &mut App) {
    let Some(window) = window.window_handle().downcast::<MultiWorkspace>() else {
        return;
    };
    // Deferred because the window is being updated right now.
    cx.defer(move |cx| {
        let Some(follow) = cx
            .try_global::<GlobalFollow>()
            .map(|global| global.0.clone())
        else {
            return;
        };
        follow.update(cx, |follow, cx| {
            let mut subscriptions = Vec::new();
            if let Some(checks) = OverseerChecks::try_global(cx) {
                subscriptions.push(cx.observe(&checks, |follow, _, cx| follow.show(false, cx)));
            }
            follow.following = Some(Following {
                target,
                window,
                shown: target,
                thread: None,
                _subscriptions: subscriptions,
            });
            follow.show(true, cx);
        });
    });
}

pub(crate) fn stop(cx: &mut App) {
    let Some(follow) = cx
        .try_global::<GlobalFollow>()
        .map(|global| global.0.clone())
    else {
        return;
    };
    if follow.read(cx).following.is_none() {
        return;
    }
    let Some(following) = follow.update(cx, |follow, cx| {
        cx.notify();
        follow.following.take()
    }) else {
        return;
    };
    // Deferred because this can be called while the followed window is being updated.
    cx.defer(move |cx| {
        following
            .window
            .update(cx, |multi_workspace, window, cx| {
                for workspace in multi_workspace.workspaces().cloned().collect::<Vec<_>>() {
                    workspace.update(cx, |workspace, cx| {
                        workspace.unfollow(CollaboratorId::Agent, window, cx);
                    });
                }
            })
            .log_err();
    });
}

impl Follow {
    /// Brings up the thread to show, if it changed, without taking focus.
    fn show(&mut self, starting: bool, cx: &mut Context<Self>) {
        let Some(following) = self.following.as_mut() else {
            return;
        };
        let is_the_overseer = ThreadMetadataStore::global(cx)
            .read(cx)
            .entry(following.target)
            .is_some_and(|metadata| is_overseer(&metadata.agent_id));
        let wanted = is_the_overseer
            .then(|| OverseerChecks::try_global(cx)?.read(cx).driving())
            .flatten()
            .unwrap_or(following.target);
        if !starting && wanted == following.shown {
            return;
        }
        following.shown = wanted;
        following.thread = None;
        let window = following.window;
        cx.notify();
        // Deferred so that the windows can be read while the overseer's thread is updating.
        let follow = cx.entity();
        cx.defer(move |cx| {
            if open_thread_in_its_window(wanted, window, false, cx)
                .log_err()
                .is_some()
            {
                follow.update(cx, |follow, cx| follow.attach(cx));
            }
        });
    }

    /// Watches the shown thread and its project once its view exists.
    fn attach(&mut self, cx: &mut Context<Self>) {
        let Some(following) = self.following.as_mut() else {
            return;
        };
        let shown = following.shown;
        let window = following.window;
        let Some((workspace, view)) = find_view(window, shown, cx) else {
            return;
        };
        let thread = view.read(cx).root_thread(cx);
        let Some(thread) = thread else {
            // Still connecting.
            following
                ._subscriptions
                .push(cx.observe(&view, |follow, view, cx| {
                    let waiting = follow
                        .following
                        .as_ref()
                        .is_some_and(|f| f.thread.is_none() && f.shown == view.read(cx).thread_id);
                    if waiting && view.read(cx).root_thread(cx).is_some() {
                        follow.attach(cx);
                    }
                }));
            return;
        };

        let project = workspace.read(cx).project().clone();
        following.thread = Some(thread.clone());
        following._subscriptions.truncate(1);
        following
            ._subscriptions
            .push(cx.subscribe(&thread, |follow, _, event, cx| {
                if matches!(
                    event,
                    AcpThreadEvent::NewEntry | AcpThreadEvent::EntryUpdated(_)
                ) {
                    follow.pin(cx);
                }
            }));
        // Every thread in a project moves the same agent location, so put ours back.
        following
            ._subscriptions
            .push(cx.subscribe(&project, |follow, _, event, cx| {
                if matches!(event, project::Event::AgentLocationChanged) {
                    follow.pin(cx);
                }
            }));
        self.pin(cx);

        cx.defer(move |cx| {
            window
                .update(cx, |_, window, cx| {
                    workspace.update(cx, |workspace, cx| {
                        // Following again would focus the followed pane.
                        if !workspace.is_being_followed(CollaboratorId::Agent) {
                            workspace.follow(CollaboratorId::Agent, window, cx);
                        }
                    });
                })
                .log_err();
        });
    }

    fn pin(&mut self, cx: &mut Context<Self>) {
        let Some(thread) = self.following.as_ref().and_then(|f| f.thread.clone()) else {
            return;
        };
        let thread = thread.read(cx);
        let Some(location) = last_location(thread) else {
            return;
        };
        thread.project().clone().update(cx, |project, cx| {
            if project.agent_location().as_ref() != Some(&location) {
                project.set_agent_location(Some(location), cx);
            }
        });
    }
}

fn last_location(thread: &AcpThread) -> Option<AgentLocation> {
    thread.entries().iter().rev().find_map(|entry| match entry {
        AgentThreadEntry::ToolCall(call) => call.resolved_locations.last()?.clone(),
        _ => None,
    })
}

fn find_view(
    window: WindowHandle<MultiWorkspace>,
    thread_id: ThreadId,
    cx: &App,
) -> Option<(Entity<Workspace>, Entity<ConversationView>)> {
    let multi_workspace = window.read(cx).ok()?;
    multi_workspace.workspaces().find_map(|workspace| {
        let is_thread = |view: &Entity<ConversationView>| view.read(cx).thread_id == thread_id;
        let in_panel = workspace
            .read(cx)
            .panel::<AgentPanel>(cx)
            .and_then(|panel| {
                panel
                    .read(cx)
                    .conversation_views()
                    .into_iter()
                    .find(is_thread)
            });
        let view = in_panel.or_else(|| {
            workspace
                .read(cx)
                .items_of_type::<ConversationView>(cx)
                .find(is_thread)
        })?;
        Some((workspace.clone(), view))
    })
}

/// Says what is being followed, and ends it on a click anywhere in the window.
pub(crate) struct FollowStatus {
    _observe: Option<Subscription>,
}

impl FollowStatus {
    fn new(cx: &mut Context<Self>) -> Self {
        let observe = cx
            .try_global::<GlobalFollow>()
            .map(|global| global.0.clone())
            .map(|follow| cx.observe(&follow, |_, _, cx| cx.notify()));
        Self { _observe: observe }
    }
}

impl Render for FollowStatus {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some((_, shown)) = following(cx) else {
            return div().into_any_element();
        };
        let title = ThreadMetadataStore::global(cx)
            .read(cx)
            .entry(shown)
            .map(|metadata| metadata.display_title())
            .unwrap_or_else(|| "a thread".into());
        let stop_on_click = canvas(
            |_, _, _| {},
            |_, _, window, _| {
                window.on_mouse_event(|_: &MouseDownEvent, phase, _, cx| {
                    if phase.capture() {
                        stop(cx);
                    }
                });
            },
        )
        .size_0();
        h_flex()
            .debug_selector(|| "following-thread".into())
            .child(stop_on_click)
            .child(
                Button::new("stop-following-thread", format!("Following {title}"))
                    .label_size(LabelSize::Small)
                    .truncate(true)
                    .tooltip(Tooltip::text("Press any key or click anywhere to stop")),
            )
            .into_any_element()
    }
}

impl StatusItemView for FollowStatus {
    fn set_active_pane_item(
        &mut self,
        _: Option<&dyn ItemHandle>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) {
    }

    fn hide_setting(&self, _: &App) -> Option<HideStatusItem> {
        None
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use agent_client_protocol::v1::schema as acp_v1;
    use gpui::{Modifiers, TestAppContext, VisualTestContext};
    use serde_json::json;

    use super::*;
    use crate::overseer::tests::{agent, run_thread_tool, setup, update};
    use crate::test_support::{
        active_session_id, active_thread_id, open_thread_with_custom_connection, send_message,
    };

    fn read_file(path: &str) -> acp_v1::SessionUpdate {
        update(json!({
            "sessionUpdate": "tool_call", "toolCallId": path, "title": "Read",
            "status": "completed", "locations": [{ "path": path, "line": 0 }],
        }))
    }

    fn followed_path(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> Option<String> {
        workspace.read_with(cx, |workspace, cx| {
            let location = workspace.project().read(cx).agent_location()?;
            let buffer = location.buffer.upgrade()?;
            let file = buffer.read(cx).file()?;
            Some(file.path().as_unix_str().to_string())
        })
    }

    #[gpui::test]
    async fn test_following_the_overseer_follows_what_it_drives(cx: &mut TestAppContext) {
        let (workspaces, mut cx) = setup(&["/project"], cx).await;
        let cx = &mut cx;
        cx.update(|_, cx| init(cx));
        let (workspace, panel) = &workspaces[0];
        let status = workspace.update_in(cx, |workspace, window, cx| {
            let status = cx.new(FollowStatus::new);
            workspace.status_bar().update(cx, |status_bar, cx| {
                status_bar.add_right_item(status.clone(), window, cx)
            });
            status
        });
        let project_fs = cx.update(|_, cx| <dyn fs::Fs>::global(cx));
        for name in ["/project/worker.txt", "/project/other.txt"] {
            project_fs
                .create_file(Path::new(name), Default::default())
                .await
                .expect("a new file");
        }
        cx.run_until_parked();

        let worker = agent("claude-acp");
        open_thread_with_custom_connection(panel, worker.clone(), cx);
        send_message(panel, cx);
        let worker_thread = active_thread_id(panel, cx);
        let worker_session = active_session_id(panel, cx);
        cx.update(|_, cx| {
            worker.send_update(worker_session.clone(), read_file("/project/worker.txt"), cx)
        });
        // The panel keeps one connection for each agent, so the second thread shares it.
        let other = worker;
        other.set_next_prompt_updates(vec![update(json!({
            "sessionUpdate": "agent_message_chunk",
            "content": { "type": "text", "text": "Hi" },
        }))]);
        open_thread_with_custom_connection(panel, other.clone(), cx);
        send_message(panel, cx);
        let other_session = active_session_id(panel, cx);
        let overseer = agent(crate::overseer::OVERSEER_AGENT_ID);
        open_thread_with_custom_connection(panel, overseer.clone(), cx);
        send_message(panel, cx);
        let overseer_thread = active_thread_id(panel, cx);
        cx.run_until_parked();

        cx.update(|window, cx| start(overseer_thread, window, cx));
        cx.run_until_parked();
        assert_eq!(
            cx.update(|_, cx| following(cx)),
            Some((overseer_thread, overseer_thread))
        );

        let input = json!({ "id": worker_thread.to_key_string(), "text": "Go on" });
        run_thread_tool(&overseer, panel, "a", "send_message", input, json!({}), cx);
        // The overseer's panel has moved on, so its thread is no longer the active one.
        assert_eq!(active_thread_id(panel, cx), worker_thread);
        assert_eq!(followed_path(workspace, cx).as_deref(), Some("worker.txt"));
        workspace.read_with(cx, |workspace, _| {
            assert!(workspace.is_being_followed(CollaboratorId::Agent));
        });

        cx.update(|_, cx| {
            other.send_update(other_session.clone(), read_file("/project/other.txt"), cx)
        });
        cx.run_until_parked();
        assert_eq!(followed_path(workspace, cx).as_deref(), Some("worker.txt"));

        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert_eq!(cx.update(|_, cx| following(cx)), None);
        workspace.read_with(cx, |workspace, _| {
            assert!(!workspace.is_being_followed(CollaboratorId::Agent));
        });

        cx.update(|window, cx| start(worker_thread, window, cx));
        cx.run_until_parked();
        cx.simulate_keystrokes("a");
        assert_eq!(cx.update(|_, cx| following(cx)), None);

        cx.update(|window, cx| start(worker_thread, window, cx));
        cx.run_until_parked();
        status.update(cx, |_, cx| cx.notify());
        cx.run_until_parked();
        let chip = cx
            .debug_bounds("following-thread")
            .expect("the status item is drawn");
        cx.simulate_click(chip.center(), Modifiers::none());
        assert_eq!(cx.update(|_, cx| following(cx)), None);
    }
}
