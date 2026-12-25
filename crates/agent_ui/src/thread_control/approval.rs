//! The prompt for letting another program take over or start a thread. Unlike
//! the system prompt, it shows the whole first message, as Markdown that scrolls,
//! and can offer to allow the program for the rest of its session.

use super::policy::{Approval, prompt_window};
use super::prompts;
use crate::agent_configuration::configure_context_server_modal::default_markdown_style;
use anyhow::{Result, bail};
use futures::channel::oneshot;
use gpui::{
    AsyncApp, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable, Global, ScrollHandle,
};
use markdown::{Markdown, MarkdownElement};
use std::sync::Arc;
use ui::{Modal, ModalFooter, ModalHeader, Section, WithScrollbar, prelude::*};
use workspace::ModalView;

pub struct ApprovalRequest {
    pub headline: &'static str,
    pub summary: String,
    /// Markdown, shown in full.
    pub message: Option<String>,
    pub client: String,
    pub offer_session: bool,
}

/// Opening a second modal would close the first, so requests take turns.
#[derive(Default)]
struct ApprovalQueue(Arc<futures::lock::Mutex<()>>);

impl Global for ApprovalQueue {}

/// Shows the request and waits for your answer. `None` means you denied it or
/// closed the prompt.
pub async fn ask(request: ApprovalRequest, cx: &mut AsyncApp) -> Result<Option<Approval>> {
    // Listed while it waits for its turn too: the person has it to answer.
    let _listed = cx.update(|cx| {
        let mut action = request.summary.clone();
        if let Some(message) = &request.message {
            action.push_str(&format!("\n\n{message}"));
        }
        let mut choices = vec!["Allow", "Deny"];
        if request.offer_session {
            choices.insert(1, "Allow for This Session");
        }
        prompts::program_request(request.headline, action, choices, cx)
    });
    let queue = cx.update(|cx| cx.default_global::<ApprovalQueue>().0.clone());
    let _turn = queue.lock().await;
    let (sender, receiver) = oneshot::channel();
    let shown = cx.update(|cx| {
        let window = prompt_window(cx)?;
        window
            .update(cx, |multi_workspace, window, cx| {
                multi_workspace.workspace().update(cx, |workspace, cx| {
                    workspace
                        .toggle_modal(window, cx, |_, cx| ApprovalModal::new(request, sender, cx))
                })
            })
            .ok()
    });
    if shown.is_none() {
        bail!("there is no Zed window to ask in");
    }
    Ok(receiver.await.ok())
}

pub(crate) struct ApprovalModal {
    focus_handle: FocusHandle,
    request: ApprovalRequest,
    message: Option<Entity<Markdown>>,
    scroll_handle: ScrollHandle,
    sender: Option<oneshot::Sender<Approval>>,
}

impl ApprovalModal {
    fn new(
        request: ApprovalRequest,
        sender: oneshot::Sender<Approval>,
        cx: &mut Context<Self>,
    ) -> Self {
        let message = request
            .message
            .clone()
            .map(|text| cx.new(|cx| Markdown::new(text.into(), None, None, cx)));
        Self {
            focus_handle: cx.focus_handle(),
            request,
            message,
            scroll_handle: ScrollHandle::new(),
            sender: Some(sender),
        }
    }

    /// `None` denies. Closing the prompt any other way denies too, because the
    /// sender is dropped with it.
    pub(crate) fn answer(&mut self, approval: Option<Approval>, cx: &mut Context<Self>) {
        if let Some(approval) = approval
            && let Some(sender) = self.sender.take()
            && sender.send(approval).is_err()
        {
            log::debug!("thread control: the request was gone before you answered");
        }
        cx.emit(DismissEvent);
    }

    #[cfg(test)]
    pub(crate) fn summary(&self) -> &str {
        &self.request.summary
    }

    #[cfg(test)]
    pub(crate) fn message(&self) -> Option<&str> {
        self.request.message.as_deref()
    }
}

impl EventEmitter<DismissEvent> for ApprovalModal {}

impl Focusable for ApprovalModal {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl ModalView for ApprovalModal {}

impl Render for ApprovalModal {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let offer_session = self.request.offer_session;
        let footer = h_flex()
            .gap_1()
            .child(
                Button::new("deny", "Deny")
                    .on_click(cx.listener(|this, _, _, cx| this.answer(None, cx))),
            )
            .when(offer_session, |footer| {
                footer.child(
                    Button::new("allow-for-session", "Allow for This Session").on_click(
                        cx.listener(|this, _, _, cx| this.answer(Some(Approval::ForSession), cx)),
                    ),
                )
            })
            .child(
                Button::new("allow", "Allow")
                    .style(ButtonStyle::Filled)
                    .on_click(cx.listener(|this, _, _, cx| this.answer(Some(Approval::Once), cx))),
            );

        div()
            .elevation_3(cx)
            .w(rems(36.))
            .key_context("ThreadControlApproval")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|this, _: &menu::Cancel, _, cx| this.answer(None, cx)))
            .child(
                Modal::new("thread-control-approval", None)
                    .header(ModalHeader::new().headline(self.request.headline))
                    .section(Section::new().child(Label::new(self.request.summary.clone())))
                    .when_some(self.message.clone(), |modal, message| {
                        modal.section(
                            Section::new().child(
                                div()
                                    .child(
                                        div()
                                            .id("thread-control-approval-message")
                                            .max_h(vh(0.5, window))
                                            .overflow_y_scroll()
                                            .track_scroll(&self.scroll_handle)
                                            .p_2()
                                            .rounded_sm()
                                            .border_1()
                                            .border_color(cx.theme().colors().border_variant)
                                            .child(MarkdownElement::new(
                                                message,
                                                default_markdown_style(window, cx),
                                            )),
                                    )
                                    .vertical_scrollbar_for(&self.scroll_handle, window, cx),
                            ),
                        )
                    })
                    .when(offer_session, |modal| {
                        modal.section(
                            Section::new().child(
                                Label::new(format!(
                                    "Allow for This Session lets {} take over any thread and start new ones, in any project and on any machine, without asking until it stops or Zed restarts. It still asks for anything else, and for a thread you take back.",
                                    self.request.client
                                ))
                                .size(LabelSize::Small)
                                .color(Color::Muted),
                            ),
                        )
                    })
                    .footer(ModalFooter::new().end_slot(footer)),
            )
    }
}
