//! Input components and the answer they send back.
//!
//! Follows the input and action rules of A2UI v1.0
//! (<https://a2ui.org/specification/v1.0-a2ui/>): an input reads and writes its bound data
//! model path locally, and nothing leaves the preview until a button with an action is
//! pressed. A report is untrusted text, so a button can only hand data to whoever showed
//! the form: it never opens a link, runs a function or touches a thread.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;

use anyhow::{Result, bail};
use chrono::{NaiveDate, NaiveDateTime, NaiveTime};
use gpui::{
    AnyElement, App, Context, Entity, Global, IntoElement, Role, Subscription, WeakEntity, Window,
    div,
};
use serde_json::{Map, Value, json};
use ui::{TintColor, prelude::*};
use ui_input::{ErasedEditorEvent, InputField};
use util::ResultExt as _;

use crate::binding;
use crate::catalog::Catalog;
use crate::preview_view::A2uiPreviewView;
use crate::protocol::ComponentSpec;
use crate::render_context::{RenderContext, placeholder};
use crate::surface::SurfaceStore;

const MAX_UNANSWERED_FORMS: usize = 256;

/// Surface ID and the input's name in the answer.
type Key = (String, String);

struct Edit {
    component_id: String,
    pointer: Option<String>,
    value: Value,
}

struct TextInput {
    field: Entity<InputField>,
    _edits: Subscription,
}

/// What the person has entered in one preview, and whether it has been sent.
#[derive(Default)]
pub struct Form {
    /// Set only for a form an agent showed. Without it nothing can be sent.
    pub(crate) id: Option<String>,
    title: String,
    /// The `message` of the answer, once sent.
    sent: Option<String>,
    edits: BTreeMap<Key, Edit>,
    text_inputs: HashMap<Key, TextInput>,
    /// The inputs drawn in the latest frame, with their values.
    fields: BTreeMap<Key, Value>,
    invalid: HashSet<Key>,
    has_button: bool,
}

impl Form {
    pub(crate) fn begin_frame(&mut self) {
        self.fields.clear();
        self.invalid.clear();
        self.has_button = false;
    }

    /// Writes what was entered back into the data model, so bound text shows it.
    pub(crate) fn apply_to(&self, store: &mut SurfaceStore) {
        for ((surface_id, _), edit) in &self.edits {
            if let Some(pointer) = &edit.pointer {
                store.set_data(surface_id, pointer, edit.value.clone());
            }
        }
    }

    /// The text of the status line, and whether the answer has gone.
    pub(crate) fn status(&self) -> Option<(String, bool)> {
        if let Some(message) = &self.sent {
            return Some((format!("✓ Answer sent: {message}"), true));
        }
        if !self.has_button {
            return None;
        }
        if self.id.is_none() {
            return Some((
                "Only a form an agent has shown can be sent. This one cannot.".to_string(),
                false,
            ));
        }
        if !self.invalid.is_empty() {
            return Some((
                "Waiting for your answer. Fix the marked field first.".to_string(),
                false,
            ));
        }
        Some(("● Waiting for your answer".to_string(), false))
    }

    fn set(&mut self, key: Key, edit: Edit, cx: &mut Context<Self>) {
        if self.sent.is_none() {
            self.edits.insert(key, edit);
            cx.notify();
        }
    }

    /// Records the answer once. Later presses change nothing.
    fn submit(&mut self, drawn_for: &str, button: Submission, cx: &mut Context<Self>) {
        let Some(form_id) = self.id.clone().filter(|id| id == drawn_for) else {
            return;
        };
        if self.sent.is_some() || !self.invalid.is_empty() {
            return;
        }
        let surfaces: HashSet<&String> = self.fields.keys().map(|(surface, _)| surface).collect();
        let values: Map<String, Value> = self
            .fields
            .iter()
            .map(|((surface, name), value)| {
                let name = if surfaces.len() > 1 {
                    format!("{surface}/{name}")
                } else {
                    name.clone()
                };
                (name, value.clone())
            })
            .collect();
        let answer = json!({
            "source": "form",
            "form_id": form_id,
            "title": self.title,
            "button": button.label,
            "action": button.action,
            "message": button.message,
            "agent_context": button.context,
            "values": values,
        });
        if let Some(record) = cx.default_global::<FormRegistry>().0.get_mut(&form_id) {
            record.answer = Some(answer);
            self.sent = Some(button.message);
            cx.notify();
            if let Some(OnFormSent(listener)) = cx.try_global::<OnFormSent>() {
                let listener = listener.clone();
                cx.defer(move |cx| listener(form_id, cx));
            }
        }
    }

    /// The report changed, so what was chosen or sent no longer answers it. Text typed into
    /// a field that is still there unchanged is kept.
    pub(crate) fn reset(&mut self, unchanged_text_fields: &HashSet<String>, cx: &mut App) {
        if let Some(form_id) = self.id.take()
            && let Some(record) = cx.default_global::<FormRegistry>().0.get_mut(&form_id)
        {
            record.replaced = true;
        }
        self.sent = None;
        self.fields.clear();
        self.invalid.clear();
        self.edits
            .retain(|_, edit| unchanged_text_fields.contains(&edit.component_id));
        let edits = &self.edits;
        self.text_inputs.retain(|key, _| edits.contains_key(key));
    }

    /// Gives the form an ID that only `owner` can read the answer of, keeping the current
    /// one while the form and its owner are the same.
    pub(crate) fn present(
        &mut self,
        title: &str,
        owner: Option<&str>,
        view: WeakEntity<A2uiPreviewView>,
        cx: &mut App,
    ) -> String {
        if let Some(form_id) = self.id.clone() {
            let same_owner = cx
                .default_global::<FormRegistry>()
                .0
                .get(&form_id)
                .is_some_and(|record| record.owner.as_deref() == owner);
            if same_owner {
                return form_id;
            }
            // Another program took over the tab: it must not inherit what was entered.
            self.reset(&HashSet::new(), cx);
        }
        let form_id = uuid::Uuid::new_v4().simple().to_string();
        let registry = &mut cx.default_global::<FormRegistry>().0;
        // An agent that keeps redrawing a form must not grow this for ever. Answers stay.
        if registry.len() >= MAX_UNANSWERED_FORMS {
            registry.retain(|_, record| {
                record.answer.is_some() || (!record.replaced && record.view.upgrade().is_some())
            });
        }
        registry.insert(
            form_id.clone(),
            Record {
                owner: owner.map(str::to_string),
                answer: None,
                replaced: false,
                waiting: Rc::new(()),
                read: false,
                delivered: false,
                view,
            },
        );
        self.title = title.to_string();
        self.id = Some(form_id.clone());
        form_id
    }
}

/// Forms shown since Zed started, so an answer can still be read after its tab has changed.
#[derive(Default)]
struct FormRegistry(HashMap<String, Record>);

impl Global for FormRegistry {}

struct Record {
    owner: Option<String>,
    answer: Option<Value>,
    replaced: bool,
    /// Shared with each call now waiting for the answer.
    waiting: Rc<()>,
    /// A call has returned the answer.
    read: bool,
    /// The answer went out as a message instead.
    delivered: bool,
    view: WeakEntity<A2uiPreviewView>,
}

struct OnFormSent(Rc<dyn Fn(String, &mut App)>);

impl Global for OnFormSent {}

/// Calls `listener` with the form's ID each time a person sends a form.
pub fn on_form_sent(listener: impl Fn(String, &mut App) + 'static, cx: &mut App) {
    cx.set_global(OnFormSent(Rc::new(listener)));
}

#[derive(Clone, Debug, PartialEq)]
pub enum FormStatus {
    Waiting,
    Answered(Value),
    /// The tab now shows something else.
    Replaced,
    /// The tab was closed unanswered.
    Closed,
    /// The answer was taken by `take_answer_for_delivery`.
    Delivered,
}

/// The state of the form `form_id`, for the program that showed it and nobody else.
pub fn form_status(form_id: &str, owner: Option<&str>, cx: &mut App) -> Result<FormStatus> {
    let record = cx
        .default_global::<FormRegistry>()
        .0
        .get_mut(form_id)
        .filter(|record| record.owner.as_deref() == owner);
    let Some(record) = record else {
        bail!("no form with this id was shown by you since Zed started");
    };
    Ok(match &record.answer {
        Some(_) if record.delivered => FormStatus::Delivered,
        Some(answer) => {
            record.read = true;
            FormStatus::Answered(answer.clone())
        }
        None if record.replaced => FormStatus::Replaced,
        None if record.view.upgrade().is_none() => FormStatus::Closed,
        None => FormStatus::Waiting,
    })
}

/// Marks a call as waiting for this form's answer until the returned value is dropped.
pub fn begin_wait(form_id: &str, owner: Option<&str>, cx: &mut App) -> Option<Rc<()>> {
    cx.default_global::<FormRegistry>()
        .0
        .get(form_id)
        .filter(|record| record.owner.as_deref() == owner)
        .map(|record| record.waiting.clone())
}

/// The answer to send as a message, once, unless a call is waiting for it or has read it.
/// The caller must deliver it to whoever showed the form and nobody else.
pub fn take_answer_for_delivery(form_id: &str, cx: &mut App) -> Option<Value> {
    let record = cx.default_global::<FormRegistry>().0.get_mut(form_id)?;
    if record.read || record.delivered || Rc::strong_count(&record.waiting) > 1 {
        return None;
    }
    let answer = record.answer.clone()?;
    record.delivered = true;
    Some(answer)
}

const INPUTS: [&str; 7] = [
    "Button",
    "ButtonGroup",
    "TextField",
    "CheckBox",
    "ChoicePicker",
    "Slider",
    "DateTimeInput",
];

pub fn has_button(store: &SurfaceStore) -> bool {
    store.surfaces().any(|surface| {
        surface.components.values().any(|component| {
            component.component == "Button" && !runs_a_function(component.prop("action"))
        })
    })
}

/// `functionCall` runs something in the client, which an untrusted report may not do.
fn runs_a_function(action: Option<&Value>) -> bool {
    action.is_some_and(|action| action.get("functionCall").is_some())
}

/// What has to stay the same for entered values to still answer the report: every
/// component, and the data that inputs and lists read.
#[derive(Default, PartialEq)]
pub(crate) struct Signature(BTreeMap<Key, (String, Map<String, Value>, Vec<Value>)>);

impl Signature {
    pub(crate) fn of(store: &SurfaceStore) -> Self {
        let mut components = BTreeMap::new();
        for surface in store.surfaces() {
            for spec in surface.components.values() {
                let mut data = Vec::new();
                let mut add = |value: &Value| {
                    if let Some(path) = value.get("@path").or_else(|| value.get("path"))
                        && let Some(path) = path.as_str()
                    {
                        data.push(surface.data_model.get(path).cloned().unwrap_or(Value::Null));
                    }
                };
                if INPUTS.contains(&spec.component.as_str()) {
                    spec.props.values().for_each(&mut add);
                }
                if let Some(children) = spec.prop("children") {
                    add(children);
                }
                components.insert(
                    (surface.id.clone(), spec.id.clone()),
                    (spec.component.clone(), spec.props.clone(), data),
                );
            }
        }
        Self(components)
    }

    pub(crate) fn unchanged_text_fields(&self, new: &Self) -> HashSet<String> {
        self.0
            .iter()
            .filter(|(key, value)| value.0 == "TextField" && new.0.get(*key) == Some(*value))
            .filter(|((_, component_id), _)| {
                !self.0.values().any(|(_, props, _)| {
                    props
                        .get("children")
                        .and_then(|children| children.get("componentId"))
                        .and_then(Value::as_str)
                        == Some(component_id)
                })
            })
            .map(|((_, component_id), _)| component_id.clone())
            .collect()
    }
}

struct Submission {
    action: Option<String>,
    label: String,
    message: String,
    context: Map<String, Value>,
}

/// One input as drawn this frame.
struct Input {
    form: Entity<Form>,
    key: Key,
    component_id: String,
    pointer: Option<String>,
    /// What was entered, or else what the report gives.
    value: Option<Value>,
    sent: bool,
    /// The form this frame shows.
    drawn_for: Option<String>,
    error: Option<String>,
}

impl Input {
    fn new(spec: &ComponentSpec, context: &mut RenderContext, cx: &mut App) -> Option<Self> {
        let form = context.form()?;
        let (name, pointer) = context.input_name(spec);
        let key = (context.surface().id.clone(), name);
        let initial = context.value(spec, "value");
        let state = form.read(cx);
        let value = state
            .edits
            .get(&key)
            .map(|edit| edit.value.clone())
            .or(initial);
        let sent = state.sent.is_some();
        let drawn_for = state.id.clone();
        let error = failed_check(spec, context);
        Some(Self {
            form,
            key,
            component_id: spec.id.clone(),
            pointer,
            value,
            sent,
            drawn_for,
            error,
        })
    }

    fn record(&self, value: Value, cx: &mut App) {
        self.form.update(cx, |form, _| {
            form.fields.insert(self.key.clone(), value);
        });
    }

    /// A handler for a press, ignored once the tab shows another form.
    fn setter(&self) -> impl Fn(Value, &mut App) + Clone + 'static {
        let form = self.form.clone();
        let drawn_for = self.drawn_for.clone();
        let store = self.store();
        move |value, cx: &mut App| {
            if form.read(cx).id == drawn_for {
                store(value, cx);
            }
        }
    }

    /// Stores a value. Holds the form weakly: the editor subscription that uses this is
    /// itself owned by the form.
    fn store(&self) -> impl Fn(Value, &mut App) + Clone + 'static {
        let form = self.form.downgrade();
        let key = self.key.clone();
        let component_id = self.component_id.clone();
        let pointer = self.pointer.clone();
        move |value, cx: &mut App| {
            let updated = form.update(cx, |form, cx| {
                form.set(
                    key.clone(),
                    Edit {
                        component_id: component_id.clone(),
                        pointer: pointer.clone(),
                        value,
                    },
                    cx,
                );
            });
            // The tab has closed, so there is nothing left to type into.
            updated.log_err();
        }
    }

    fn id(&self, suffix: impl std::fmt::Display) -> ElementId {
        ElementId::from(format!("a2ui/{}/{}/{suffix}", self.key.0, self.key.1))
    }

    fn frame(&self, label: Option<String>, control: impl IntoElement) -> AnyElement {
        v_flex()
            .gap_1()
            .children(label.map(|label| Label::new(label).weight(gpui::FontWeight::SEMIBOLD)))
            .child(control)
            .children(
                self.error
                    .clone()
                    .map(|error| Label::new(error).size(LabelSize::Small).color(Color::Error)),
            )
            .into_any_element()
    }
}

/// The message of the first `@checks` rule that does not hold.
fn failed_check(spec: &ComponentSpec, context: &mut RenderContext) -> Option<String> {
    let checks = spec.prop("@checks")?.as_array()?;
    for check in checks {
        let result = check
            .get("condition")
            .and_then(|condition| binding::resolve(condition, &context.scope()).ok());
        let holds = match &result {
            Some(Value::Bool(holds)) => *holds,
            Some(result) => result.get("valid") == Some(&Value::Bool(true)),
            None => false,
        };
        if !holds {
            return Some(
                check
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("This value is not allowed")
                    .to_string(),
            );
        }
    }
    None
}

/// `{label, value}` objects, or plain values that are their own label.
fn options(spec: &ComponentSpec, context: &mut RenderContext) -> Vec<(String, Value)> {
    let text = |value: &Value| match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    };
    context
        .list(spec, "options")
        .unwrap_or_default()
        .into_iter()
        .map(|option| {
            let value = option
                .get("value")
                .cloned()
                .unwrap_or_else(|| option.clone());
            let label = option.get("label").map_or_else(|| text(&value), text);
            (label, value)
        })
        .collect()
}

fn choice_button(
    id: ElementId,
    label: String,
    selected: bool,
    role: Role,
    disabled: bool,
) -> Button {
    let icon = if selected {
        IconName::Check
    } else {
        IconName::Circle
    };
    Button::new(id, label)
        .size(ButtonSize::Large)
        .style(ButtonStyle::Outlined)
        .selected_style(ButtonStyle::Tinted(TintColor::Accent))
        .toggle_state(selected)
        .start_icon(Icon::new(icon).size(IconSize::Small))
        .aria_role(role)
        .tab_index(0isize)
        .disabled(disabled)
}

fn render_choice_picker(
    spec: &ComponentSpec,
    context: &mut RenderContext,
    _: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let label = context.string(spec, "label");
    let multiple = context.string(spec, "variant").as_deref() == Some("multipleSelection");
    let options = options(spec, context);
    let Some(input) = Input::new(spec, context, cx) else {
        return placeholder("ChoicePicker", cx);
    };
    // A2UI's value is a list of strings, also when only one may be chosen.
    let mut selected = match &input.value {
        Some(Value::Array(values)) => values.clone(),
        Some(Value::Null) | None => Vec::new(),
        Some(value) => vec![value.clone()],
    };
    // A preset that matches no option cannot be seen, so it is not an answer.
    selected.retain(|chosen| options.iter().any(|(_, value)| value == chosen));
    input.record(Value::Array(selected.clone()), cx);
    let role = if multiple {
        Role::CheckBox
    } else {
        Role::RadioButton
    };
    let buttons = options
        .into_iter()
        .enumerate()
        .map(|(index, (text, value))| {
            let is_selected = selected.contains(&value);
            let set = input.setter();
            let selected = selected.clone();
            choice_button(input.id(index), text, is_selected, role, input.sent)
                .full_width()
                .on_click(move |_, _, cx| {
                    let mut next = if multiple {
                        selected.clone()
                    } else {
                        Vec::new()
                    };
                    if multiple && is_selected {
                        next.retain(|chosen| *chosen != value);
                    } else {
                        next.push(value.clone());
                    }
                    set(Value::Array(next), cx);
                })
        });
    let control = v_flex().gap_1().children(buttons);
    input.frame(label, control)
}

fn render_button_group(
    spec: &ComponentSpec,
    context: &mut RenderContext,
    _: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let label = context.string(spec, "label");
    let options = options(spec, context);
    let Some(input) = Input::new(spec, context, cx) else {
        return placeholder("ButtonGroup", cx);
    };
    let chosen = input
        .value
        .clone()
        .filter(|chosen| options.iter().any(|(_, value)| value == chosen));
    input.record(chosen.unwrap_or(Value::Null), cx);
    let buttons = options
        .into_iter()
        .enumerate()
        .map(|(index, (text, value))| {
            let is_selected = input.value.as_ref() == Some(&value);
            let set = input.setter();
            choice_button(
                input.id(index),
                text,
                is_selected,
                Role::RadioButton,
                input.sent,
            )
            .on_click(move |_, _, cx| set(value.clone(), cx))
        });
    let control = h_flex().flex_wrap().gap_1().children(buttons);
    input.frame(label, control)
}

fn render_check_box(
    spec: &ComponentSpec,
    context: &mut RenderContext,
    _: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let label = context
        .string(spec, "label")
        .unwrap_or_else(|| spec.id.clone());
    let Some(input) = Input::new(spec, context, cx) else {
        return placeholder("CheckBox", cx);
    };
    let checked = input.value == Some(Value::Bool(true));
    input.record(Value::Bool(checked), cx);
    let set = input.setter();
    let control = h_flex().child(
        choice_button(input.id("box"), label, checked, Role::CheckBox, input.sent)
            .on_click(move |_, _, cx| set(Value::Bool(!checked), cx)),
    );
    input.frame(None, control)
}

fn render_slider(
    spec: &ComponentSpec,
    context: &mut RenderContext,
    _: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let label = context.string(spec, "label");
    let min = context.number(spec, "min").unwrap_or(0.);
    let max = context.number(spec, "max").unwrap_or(100.).max(min);
    let steps = context
        .number(spec, "steps")
        .filter(|steps| *steps >= 1.)
        .unwrap_or_else(|| (max - min).clamp(1., 100.).round());
    let step = (max - min) / steps;
    let Some(input) = Input::new(spec, context, cx) else {
        return placeholder("Slider", cx);
    };
    let current = input
        .value
        .as_ref()
        .and_then(Value::as_f64)
        .unwrap_or(min)
        .clamp(min, max);
    input.record(number(current), cx);
    let stepper = |suffix: &str, text: &'static str, name: &str, next: f64| {
        let set = input.setter();
        Button::new(input.id(suffix), text)
            .size(ButtonSize::Large)
            .style(ButtonStyle::Outlined)
            .aria_label(SharedString::from(format!(
                "{name} {}",
                label.as_deref().unwrap_or("value")
            )))
            .tab_index(0isize)
            .disabled(input.sent || next == current)
            .on_click(move |_, _, cx| set(number(next), cx))
    };
    let control = h_flex()
        .gap_2()
        .child(stepper("less", "−", "Decrease", (current - step).max(min)))
        .child(Label::new(format!(
            "{} of {}–{}",
            number(current),
            number(min),
            number(max)
        )))
        .child(stepper("more", "+", "Increase", (current + step).min(max)));
    input.frame(label, control)
}

/// Whole numbers are sent as integers, and rounding noise from stepping is dropped.
fn number(value: f64) -> Value {
    let value = (value * 1e6).round() / 1e6;
    if value.fract() == 0. && value.abs() < 9e15 {
        json!(value as i64)
    } else {
        json!(value)
    }
}

fn render_text_field(
    spec: &ComponentSpec,
    context: &mut RenderContext,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let label = context.string(spec, "label");
    let placeholder_text = context.string(spec, "placeholder").unwrap_or_default();
    let variant = context.string(spec, "variant").unwrap_or_default();
    let Some(mut input) = Input::new(spec, context, cx) else {
        return placeholder("TextField", cx);
    };
    // Masked text cannot be read, so a preset would send words the person never saw.
    if variant == "obscured" && !input.form.read(cx).edits.contains_key(&input.key) {
        input.value = None;
    }
    let text = input_text(&input);
    let field = text_input(&input, &text, &placeholder_text, &variant, window, cx);
    if variant == "number" && !text.is_empty() && text.trim().parse::<f64>().is_err() {
        input.error = Some("Enter a number".to_string());
        input
            .form
            .update(cx, |form, _| form.invalid.insert(input.key.clone()));
    }
    input.record(Value::String(text), cx);
    input.frame(label, field)
}

fn render_date_time_input(
    spec: &ComponentSpec,
    context: &mut RenderContext,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let label = context.string(spec, "label");
    let date = context.bool(spec, "enableDate").unwrap_or(false);
    let time = context.bool(spec, "enableTime").unwrap_or(false);
    let min = context.string(spec, "min");
    let max = context.string(spec, "max");
    let Some(mut input) = Input::new(spec, context, cx) else {
        return placeholder("DateTimeInput", cx);
    };
    let format = match (date, time) {
        (true, true) | (false, false) => "YYYY-MM-DDTHH:MM",
        (true, false) => "YYYY-MM-DD",
        (false, true) => "HH:MM",
    };
    let text = input_text(&input);
    let field = text_input(&input, &text, format, "", window, cx);
    if let Some(error) = date_time_error(&text, format, min.as_deref(), max.as_deref()) {
        input.error = Some(error);
        input
            .form
            .update(cx, |form, _| form.invalid.insert(input.key.clone()));
    }
    input.record(Value::String(text), cx);
    input.frame(label.or_else(|| Some(format.to_string())), field)
}

fn parse_date_time(text: &str, format: &str) -> Option<NaiveDateTime> {
    let text = text.trim();
    match format {
        "YYYY-MM-DD" => NaiveDate::parse_from_str(text, "%Y-%m-%d")
            .ok()
            .map(|date| date.and_time(NaiveTime::MIN)),
        "HH:MM" => NaiveTime::parse_from_str(text, "%H:%M")
            .ok()
            .and_then(|time| Some(NaiveDate::from_ymd_opt(2000, 1, 1)?.and_time(time))),
        _ => NaiveDateTime::parse_from_str(text, "%Y-%m-%dT%H:%M").ok(),
    }
}

/// An empty field is allowed: `@checks` says whether an answer is required.
fn date_time_error(
    text: &str,
    format: &str,
    min: Option<&str>,
    max: Option<&str>,
) -> Option<String> {
    if text.is_empty() {
        return None;
    }
    let Some(value) = parse_date_time(text, format) else {
        return Some(format!("Write it as {format}"));
    };
    let bound = |bound: Option<&str>| bound.and_then(|bound| parse_date_time(bound, format));
    if bound(min).is_some_and(|min| value < min) {
        return min.map(|min| format!("Not before {min}"));
    }
    if bound(max).is_some_and(|max| value > max) {
        return max.map(|max| format!("Not after {max}"));
    }
    None
}

fn input_text(input: &Input) -> String {
    match &input.value {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Null) | None => String::new(),
        Some(value) => value.to_string(),
    }
}

/// The editor for a text input, created on first use and kept while the form lasts.
fn text_input(
    input: &Input,
    text: &str,
    placeholder_text: &str,
    variant: &str,
    window: &mut Window,
    cx: &mut App,
) -> Entity<InputField> {
    let existing = input
        .form
        .read(cx)
        .text_inputs
        .get(&input.key)
        .map(|text_input| text_input.field.clone());
    let field = match existing {
        Some(field) => field,
        None => {
            let field = cx.new(|cx| {
                InputField::new(window, cx, placeholder_text)
                    .tab_index(0)
                    .masked(variant == "obscured")
            });
            let editor = field.read(cx).editor().clone();
            if variant == "longText" {
                editor.set_multiline(Some(8), window, cx);
            }
            editor.set_text(text, window, cx);
            let edits = editor.subscribe(
                Box::new({
                    let editor = editor.clone();
                    let set = input.store();
                    move |event, _, cx| {
                        if event == ErasedEditorEvent::BufferEdited {
                            set(Value::String(editor.text(cx)), cx);
                        }
                    }
                }),
                window,
                cx,
            );
            input.form.update(cx, |form, _| {
                form.text_inputs.insert(
                    input.key.clone(),
                    TextInput {
                        field: field.clone(),
                        _edits: edits,
                    },
                );
            });
            field
        }
    };
    let editor = field.read(cx).editor().clone();
    if editor.text(cx) != text {
        editor.set_text(text, window, cx);
    }
    editor.set_read_only(input.sent, cx);
    field
}

/// A button's words: its `label`, or the text of the child A2UI gives it.
fn button_label(spec: &ComponentSpec, context: &mut RenderContext) -> String {
    if let Some(label) = context.string(spec, "label") {
        return label;
    }
    let child = spec
        .prop("child")
        .and_then(Value::as_str)
        .and_then(|child| context.surface().component(child));
    child
        .and_then(|child| context.string(child, "text"))
        .unwrap_or_else(|| spec.id.clone())
}

fn render_button(
    spec: &ComponentSpec,
    context: &mut RenderContext,
    _: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let label = button_label(spec, context);
    let id = SharedString::from(format!("a2ui-button-{}", spec.id));
    let action = spec.prop("action");
    // Views Zed generates itself handle their own actions (decision 0009).
    if let Some(action) = action
        && let Some(listener) = context.action_listener(spec, action)
    {
        return Button::new(id, label)
            .style(ButtonStyle::Filled)
            .on_click(listener)
            .into_any_element();
    }
    let Some(form) = context.form() else {
        return placeholder(label, cx);
    };
    let runs_a_function = runs_a_function(action);
    let event = action.map(|action| action.get("event").unwrap_or(action));
    let name = event
        .and_then(|event| event.get("name"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let message = event
        .and_then(|event| event.get("userMessage"))
        .and_then(|message| binding::resolve_string(message, &context.scope()).ok())
        .unwrap_or_else(|| label.clone());
    let action_context = event
        .and_then(|event| event.get("context"))
        .and_then(|raw| binding::resolve(raw, &context.scope()).ok())
        .and_then(|resolved| match resolved {
            Value::Object(resolved) => Some(resolved),
            _ => None,
        })
        .unwrap_or_default();
    let error = failed_check(spec, context);
    let primary = context.string(spec, "variant").as_deref() == Some("primary");

    let state = form.read(cx);
    let sent = state.sent.is_some();
    let drawn_for = state.id.clone();
    let disabled = sent || drawn_for.is_none() || runs_a_function || error.is_some();
    if !runs_a_function {
        form.update(cx, |form, _| form.has_button = true);
    }
    // The agent wrote the message, so it is shown before it can be sent as the person's.
    let preview = (message != label).then(|| format!("Sends: {message}"));
    let button = Button::new(id, label.clone())
        .size(ButtonSize::Large)
        .style(if primary {
            ButtonStyle::Tinted(TintColor::Accent)
        } else {
            ButtonStyle::Filled
        })
        .tab_index(0isize)
        .disabled(disabled)
        .on_click(move |_, _, cx| {
            let submission = Submission {
                action: name.clone(),
                label: label.clone(),
                message: message.clone(),
                context: action_context.clone(),
            };
            if let Some(drawn_for) = &drawn_for {
                form.update(cx, |form, cx| form.submit(drawn_for, submission, cx));
            }
        });
    v_flex()
        .items_start()
        .gap_1()
        .child(div().child(button))
        .children(preview.map(|preview| Label::new(preview).size(LabelSize::Small)))
        .children(error.map(|error| Label::new(error).size(LabelSize::Small).color(Color::Muted)))
        .into_any_element()
}

pub fn register(catalog: &mut Catalog) {
    catalog.register("Button", render_button);
    catalog.register("ButtonGroup", render_button_group);
    catalog.register("TextField", render_text_field);
    catalog.register("CheckBox", render_check_box);
    catalog.register("ChoicePicker", render_choice_picker);
    catalog.register("Slider", render_slider);
    catalog.register("DateTimeInput", render_date_time_input);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store(jsonl: &str) -> SurfaceStore {
        SurfaceStore::from(crate::openui::parse_report(jsonl).0)
    }

    #[test]
    fn scenario_typed_text_survives_a_change_elsewhere_but_choices_do_not() {
        let old = store(
            "root = Column([pick, note])\npick = ChoicePicker(\"Q1\", [\"a\"])\nnote = TextField(\"Why\")",
        );
        let same = store(
            "root = Column([pick, note])\npick = ChoicePicker(\"Q1\", [\"a\"])\nnote = TextField(\"Why\")",
        );
        let new = store(
            "root = Column([pick, note])\npick = ChoicePicker(\"Q2\", [\"a\"])\nnote = TextField(\"Why\")",
        );
        assert!(Signature::of(&old) == Signature::of(&same));
        assert!(Signature::of(&old) != Signature::of(&new));
        assert_eq!(
            Signature::of(&old).unchanged_text_fields(&Signature::of(&new)),
            HashSet::from(["note".to_string()])
        );
    }

    #[test]
    fn dates_and_times_are_checked_against_their_format_and_range() {
        assert_eq!(date_time_error("", "YYYY-MM-DD", None, None), None);
        assert_eq!(
            date_time_error("2026-12-26", "YYYY-MM-DD", None, None),
            None
        );
        assert!(date_time_error("26/12/2026", "YYYY-MM-DD", None, None).is_some());
        assert!(date_time_error("09:00", "HH:MM", Some("10:00"), None).is_some());
        assert!(date_time_error("2027-01-01", "YYYY-MM-DD", None, Some("2026-12-31")).is_some());
    }

    #[test]
    fn scenario_a_button_that_runs_a_function_cannot_send() {
        for action in ["@Set($n, 1)", "@OpenUrl(\"https://example.com\")"] {
            let report = format!("root = Column([go])\ngo = Button(\"Go\", {action})\n$n = 0");
            assert!(!has_button(&store(&report)), "{action}");
        }
        assert!(has_button(&store(
            "root = Column([go])\ngo = Button(\"Go\", @ToAssistant(\"Yes\"))"
        )));
    }

    #[test]
    fn whole_slider_values_are_integers() {
        assert_eq!(number(3.), json!(3));
        assert_eq!(number(0.1 + 0.2), json!(0.3));
    }
}
