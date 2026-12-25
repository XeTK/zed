//! Reading and changing the model a thread runs on. A change applies to that
//! thread only: nothing here saves it as your default.

use super::live_conversation_views;
use crate::conversation_view::ConversationView;
use crate::thread_metadata_store::ThreadId;
use acp_thread::AgentSessionConfigOptions;
use agent_client_protocol::v2::schema as acp;
use anyhow::{Context as _, Result, bail};
use gpui::{App, AsyncApp, Entity};
use language_model::{LanguageModelRegistry, SelectedModel};
use serde_json::{Value, json};
use std::{rc::Rc, str::FromStr as _, time::Duration};

const UNKNOWN: &str = "unknown";
const DEFAULTS_TIMEOUT: Duration = Duration::from_secs(20);

/// A model as the agent offers it: the value that selects it, and its name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    pub value: String,
    pub name: String,
}

/// The session option an external agent offers for choosing its model.
struct ModelOption {
    options: Rc<dyn AgentSessionConfigOptions>,
    config_id: acp::SessionConfigId,
    current: String,
    choices: Vec<Choice>,
}

fn model_option(view: &Entity<ConversationView>, cx: &App) -> Option<ModelOption> {
    let thread = view.read(cx).root_thread(cx)?;
    let thread = thread.read(cx);
    let options = thread
        .connection()
        .session_config_options(thread.session_id(), cx)?;
    options.config_options().into_iter().find_map(|option| {
        if option.category != Some(acp::SessionConfigOptionCategory::Model) {
            return None;
        }
        let acp::SessionConfigKind::Select(select) = option.kind else {
            return None;
        };
        let entries = match select.options {
            acp::SessionConfigSelectOptions::Ungrouped(entries) => entries,
            acp::SessionConfigSelectOptions::Grouped(groups) => {
                groups.into_iter().flat_map(|group| group.options).collect()
            }
            _ => return None,
        };
        Some(ModelOption {
            options: options.clone(),
            config_id: option.config_id,
            current: select.current_value.0.to_string(),
            choices: entries
                .into_iter()
                .map(|entry| Choice {
                    value: entry.value.0.to_string(),
                    name: entry.name,
                })
                .collect(),
        })
    })
}

/// The models Zed's own agent can use, as `provider/model-id`.
pub fn native_choices(cx: &App) -> Vec<Choice> {
    LanguageModelRegistry::read_global(cx)
        .available_models(cx)
        .map(|model| Choice {
            value: format!("{}/{}", model.provider_id().0, model.id().0),
            name: model.name().0.to_string(),
        })
        .collect()
}

/// The one choice `requested` names, by value or else by name. Never a near miss.
pub fn resolve(requested: &str, choices: &[Choice]) -> Result<Choice> {
    let by_value = choices.iter().find(|choice| choice.value == requested);
    let mut by_name = choices
        .iter()
        .filter(|choice| choice.name.eq_ignore_ascii_case(requested));
    let found = by_value.or_else(|| match (by_name.next(), by_name.next()) {
        (Some(only), None) => Some(only),
        _ => None,
    });
    let Some(found) = found else {
        let listed = choices
            .iter()
            .map(|choice| format!("{} ({})", choice.value, choice.name))
            .collect::<Vec<_>>()
            .join(", ");
        bail!(
            "the model {requested:?} is not available. The choices are: {}",
            if listed.is_empty() { "none" } else { &listed }
        );
    };
    Ok(found.clone())
}

/// The choices an open thread offers, or an error if its agent offers none.
pub fn choices(view: &Entity<ConversationView>, cx: &App) -> Result<Vec<Choice>> {
    if view.read(cx).as_native_thread(cx).is_some() {
        return Ok(native_choices(cx));
    }
    Ok(model_option(view, cx)
        .context("this agent doesn't let Zed choose its model")?
        .choices)
}

/// Selects `requested` for this thread and says so in it. On any error the
/// thread keeps the model it had. Returns the chosen model's value.
pub async fn apply(
    view: &Entity<ConversationView>,
    requested: &str,
    client: &str,
    cx: &mut AsyncApp,
) -> Result<String> {
    // Your default options are still being applied to a new session, and would
    // overwrite a model set before they are done.
    let started = std::time::Instant::now();
    while cx.update(|cx| {
        model_option(view, cx).is_some_and(|option| option.options.is_applying_defaults())
    }) {
        if started.elapsed() > DEFAULTS_TIMEOUT {
            bail!("the agent did not finish starting in time");
        }
        cx.background_executor()
            .timer(Duration::from_millis(100))
            .await;
    }

    let chosen = cx.update(|cx| resolve(requested, &choices(view, cx)?))?;
    if let Some(thread) = cx.update(|cx| view.read(cx).as_native_thread(cx)) {
        cx.update(|cx| -> Result<()> {
            let selected = SelectedModel::from_str(&chosen.value).map_err(anyhow::Error::msg)?;
            let model = LanguageModelRegistry::global(cx)
                .update(cx, |registry, cx| registry.select_model(&selected, cx))
                .context("the model is no longer available")?;
            thread.update(cx, |thread, cx| thread.set_model(model, cx));
            Ok(())
        })?;
    } else {
        set_option(view, &chosen.value, cx).await?;
    }

    cx.update(|cx| {
        if let Some(thread) = view.read(cx).root_thread(cx) {
            let notice = acp::Notice::new(
                acp::NoticeSeverity::Info,
                format!("{client} set this thread's model to {}", chosen.name),
            );
            thread.update(cx, |thread, cx| thread.push_notice(notice, cx));
        }
    });
    Ok(chosen.value)
}

async fn set_option(view: &Entity<ConversationView>, value: &str, cx: &mut AsyncApp) -> Result<()> {
    let option = cx
        .update(|cx| model_option(view, cx))
        .context("this agent doesn't let Zed choose its model")?;
    let set = |value: String, cx: &mut App| {
        option.options.set_config_option(
            option.config_id.clone(),
            acp::SessionConfigOptionValue::id(value),
            cx,
        )
    };
    cx.update(|cx| set(value.to_string(), cx))
        .await
        .context("the agent refused the model change")?;
    let now = cx.update(|cx| model_option(view, cx).map(|option| option.current));
    if now.as_deref() != Some(value) {
        cx.update(|cx| set(option.current.clone(), cx))
            .await
            .context("the model did not change, and the old one could not be restored")?;
        bail!("the agent did not switch to {value:?}");
    }
    Ok(())
}

/// The thread's current model, or `None` if it is not open or does not say.
pub fn current(view: &Entity<ConversationView>, cx: &App) -> Option<String> {
    if let Some(thread) = view.read(cx).as_native_thread(cx) {
        let model = thread.read(cx).model()?;
        return Some(format!("{}/{}", model.provider_id().0, model.id().0));
    }
    Some(model_option(view, cx)?.current)
}

pub fn current_or_unknown(model: Option<String>) -> Value {
    json!(model.unwrap_or_else(|| UNKNOWN.to_string()))
}

/// Adds `model` and `model_choices` to what is reported about a thread.
pub fn report(thread_id: ThreadId, result: &mut Value, cx: &App) {
    let view = live_conversation_views(cx)
        .into_iter()
        .map(|(_, view)| view)
        .find(|view| view.read(cx).thread_id == thread_id);
    result["model"] = current_or_unknown(view.as_ref().and_then(|view| current(view, cx)));
    result["model_choices"] = match view.as_ref().and_then(|view| choices(view, cx).ok()) {
        Some(choices) => choices
            .iter()
            .map(|choice| json!({ "value": choice.value, "name": choice.name }))
            .collect(),
        None => json!(UNKNOWN),
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    fn choice(value: &str, name: &str) -> Choice {
        Choice {
            value: value.to_string(),
            name: name.to_string(),
        }
    }

    fn choices() -> Vec<Choice> {
        vec![
            choice("anthropic/haiku", "Haiku"),
            choice("anthropic/sonnet", "Sonnet"),
            choice("openai/sonnet", "Sonnet"),
            choice("Haiku", "Small"),
        ]
    }

    #[test]
    fn test_a_value_names_its_model_exactly() {
        assert_eq!(
            resolve("anthropic/sonnet", &choices()).unwrap(),
            choice("anthropic/sonnet", "Sonnet")
        );
    }

    #[test]
    fn test_a_unique_name_names_its_model_in_any_case() {
        assert_eq!(
            resolve("HAIKU", &choices()).unwrap(),
            choice("anthropic/haiku", "Haiku")
        );
    }

    #[test]
    fn test_a_value_wins_over_a_name_that_is_the_same_text() {
        assert_eq!(
            resolve("Haiku", &choices()).unwrap(),
            choice("Haiku", "Small")
        );
    }

    #[test]
    fn test_an_ambiguous_name_is_refused_and_lists_the_choices() {
        let error = resolve("sonnet", &choices()).unwrap_err();
        assert!(
            format!("{error:#}").contains("openai/sonnet (Sonnet)"),
            "{error:#}"
        );
    }

    #[test]
    fn test_an_unknown_model_is_refused_and_lists_the_choices() {
        let error = resolve("gpt", &choices()).unwrap_err();
        assert!(
            format!("{error:#}").contains("anthropic/haiku (Haiku)"),
            "{error:#}"
        );
        let error = resolve("gpt", &[]).unwrap_err();
        assert!(format!("{error:#}").contains("none"), "{error:#}");
    }
}
