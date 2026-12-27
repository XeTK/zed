//! What is scheduled, and the form to schedule another message for a thread.

use gpui::{DismissEvent, Entity, EventEmitter, FocusHandle, Focusable, Subscription};
use ui::{Modal, ModalFooter, ModalHeader, Section, prelude::*};
use ui_input::InputField;
use workspace::ModalView;

use crate::{
    DEFAULT_THREAD_TITLE,
    scheduled_runs::{Repeat, Scheduled, ScheduledRuns, describe_time, parse_when},
    thread_metadata_store::{ThreadId, ThreadMetadataStore},
};

pub(crate) struct ScheduleModal {
    runs: Entity<ScheduledRuns>,
    thread_id: ThreadId,
    message: Entity<InputField>,
    when: Entity<InputField>,
    repeat: Repeat,
    error: Option<SharedString>,
    focus_handle: FocusHandle,
    _runs_changed: Subscription,
}

impl ScheduleModal {
    pub(crate) fn new(
        runs: Entity<ScheduledRuns>,
        thread_id: ThreadId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let message = cx.new(|cx| {
            InputField::new(window, cx, "Carry on with the plan")
                .label("Message")
                .tab_index(1)
        });
        let when = cx.new(|cx| {
            InputField::new(window, cx, "09:00 or 2027-01-05 09:00")
                .label("When")
                .tab_index(2)
        });
        Self {
            _runs_changed: cx.observe(&runs, |_, _, cx| cx.notify()),
            runs,
            thread_id,
            message,
            when,
            repeat: Repeat::Once,
            error: None,
            focus_handle: cx.focus_handle(),
        }
    }

    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let message = self.message.read(cx).text(cx);
        let when = self.when.read(cx).text(cx);
        let thread_id = self.thread_id;
        let repeat = self.repeat;
        let result = self.runs.update(cx, |runs, cx| {
            match parse_when(&when, runs.now(), runs.zone()) {
                Some(first) => runs.schedule(thread_id, &message, first, repeat, cx),
                None => Err(anyhow::anyhow!("Give a time as 09:00 or 2027-01-05 09:00")),
            }
        });
        match result {
            Ok(()) => {
                self.error = None;
                self.message.update(cx, |field, cx| field.clear(window, cx));
            }
            Err(error) => self.error = Some(format!("{error:#}").into()),
        }
        cx.notify();
    }

    fn render_scheduled(
        &self,
        index: usize,
        id: ThreadId,
        scheduled: Scheduled,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let runs = self.runs.read(cx);
        let next = match scheduled.next_at {
            _ if scheduled.paused => "Paused".to_string(),
            Some(next) => describe_time(next, runs.now())
                .map(|time| format!("Next: {time}"))
                .unwrap_or_default(),
            None => "Sent".to_string(),
        };
        let paused = scheduled.paused;
        h_flex()
            .w_full()
            .gap_2()
            .justify_between()
            .child(
                v_flex()
                    .min_w_0()
                    .child(Label::new(thread_title(scheduled.thread_id, cx)).truncate())
                    .child(
                        Label::new(scheduled.message)
                            .size(LabelSize::Small)
                            .truncate(),
                    )
                    .child(
                        Label::new(format!("{next} · {}", scheduled.repeat.label()))
                            .size(LabelSize::Small)
                            .color(Color::Muted),
                    )
                    .children(scheduled.note.map(|note| {
                        Label::new(note)
                            .size(LabelSize::Small)
                            .color(Color::Warning)
                    })),
            )
            .child(
                h_flex()
                    .flex_none()
                    .gap_1()
                    .child(
                        Button::new(("pause", index), if paused { "Resume" } else { "Pause" })
                            .tab_index(0isize)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.runs
                                    .update(cx, |runs, cx| runs.set_paused(id, !paused, cx));
                            })),
                    )
                    .child(
                        Button::new(("delete", index), "Delete")
                            .tab_index(0isize)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.runs.update(cx, |runs, cx| runs.delete(id, cx));
                            })),
                    ),
            )
            .into_any_element()
    }
}

fn thread_title(thread_id: ThreadId, cx: &App) -> SharedString {
    ThreadMetadataStore::try_global(cx)
        .and_then(|store| store.read(cx).entry(thread_id)?.title())
        .unwrap_or_else(|| DEFAULT_THREAD_TITLE.into())
}

impl EventEmitter<DismissEvent> for ScheduleModal {}

impl Focusable for ScheduleModal {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.message.focus_handle(cx)
    }
}

impl ModalView for ScheduleModal {}

impl Render for ScheduleModal {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let schedules = self.runs.read(cx).schedules();
        let list = v_flex()
            .id("scheduled-messages")
            .max_h(rems(18.))
            .overflow_y_scroll()
            .gap_2()
            .when(schedules.is_empty(), |list| {
                list.child(Label::new("Nothing is scheduled.").color(Color::Muted))
            })
            .children(
                schedules
                    .into_iter()
                    .enumerate()
                    .map(|(index, (id, scheduled))| {
                        self.render_scheduled(index, id, scheduled, cx)
                    }),
            );
        let repeats = h_flex().gap_1().children(Repeat::ALL.map(|repeat| {
            Button::new(repeat.label(), repeat.label())
                .toggle_state(self.repeat == repeat)
                .selected_style(ButtonStyle::Filled)
                .tab_index(0isize)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.repeat = repeat;
                    cx.notify();
                }))
        }));
        let form = v_flex()
            .gap_2()
            .child(Label::new(format!(
                "New message to \"{}\"",
                thread_title(self.thread_id, cx)
            )))
            .child(self.message.clone())
            .child(self.when.clone())
            .child(repeats)
            .children(
                self.error
                    .clone()
                    .map(|error| Label::new(error).color(Color::Error)),
            );

        div()
            .elevation_3(cx)
            .w(rems(34.))
            .key_context("ScheduleModal")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|_, _: &menu::Cancel, _, cx| cx.emit(DismissEvent)))
            .on_action(cx.listener(|this, _: &menu::Confirm, window, cx| this.add(window, cx)))
            .on_action(|_: &menu::SelectNext, window, cx| window.focus_next(cx))
            .on_action(|_: &menu::SelectPrevious, window, cx| window.focus_prev(cx))
            .child(
                Modal::new("schedule-message", None)
                    .header(ModalHeader::new().headline("Scheduled Messages"))
                    .section(Section::new().child(list))
                    .section(Section::new().child(form))
                    .footer(
                        ModalFooter::new().end_slot(
                            h_flex()
                                .gap_1()
                                .child(
                                    Button::new("close", "Close")
                                        .tab_index(0isize)
                                        .on_click(cx.listener(|_, _, _, cx| cx.emit(DismissEvent))),
                                )
                                .child(
                                    Button::new("schedule", "Schedule")
                                        .style(ButtonStyle::Filled)
                                        .tab_index(0isize)
                                        .on_click(
                                            cx.listener(|this, _, window, cx| this.add(window, cx)),
                                        ),
                                ),
                        ),
                    ),
            )
    }
}
