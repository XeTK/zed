//! The message box's control for whether agents may create and archive threads.
//!
//! Only its menu entries write the settings, so a change takes a person's click or
//! key press. No action or thread-control tool is offered for it on purpose.

use agent_settings::AgentSettings;
use fs::Fs;
use gpui::{App, accesskit::Role};
use settings::{
    Settings as _, ThreadControlMode, ThreadControlPermission, ThreadControlPermissionsContent,
    update_settings_file,
};
use ui::{ContextMenu, PopoverMenu, Tooltip, prelude::*};

#[derive(Clone, Copy)]
enum Operation {
    Create,
    Archive,
}

impl Operation {
    fn current(self, cx: &App) -> ThreadControlPermission {
        let permissions = AgentSettings::get_global(cx).thread_control_permissions;
        match self {
            Self::Create => permissions.create_thread,
            Self::Archive => permissions.archive_thread,
        }
    }

    fn set(
        self,
        permissions: &mut ThreadControlPermissionsContent,
        value: ThreadControlPermission,
    ) {
        match self {
            Self::Create => permissions.create_thread = Some(value),
            Self::Archive => permissions.archive_thread = Some(value),
        }
    }
}

fn permission_name(permission: ThreadControlPermission) -> &'static str {
    match permission {
        ThreadControlPermission::Deny => "Deny",
        ThreadControlPermission::Ask => "Ask",
        ThreadControlPermission::Allow => "Allow",
    }
}

/// Why the permissions do nothing at the moment, if they do nothing.
fn not_in_effect(mode: ThreadControlMode) -> Option<&'static str> {
    match mode {
        ThreadControlMode::Off => Some("Not in effect: thread control is off."),
        ThreadControlMode::ReadOnly => Some("Not in effect: thread control is read only."),
        ThreadControlMode::ReadWrite => None,
    }
}

fn spoken_name(cx: &App) -> String {
    let mut name = format!(
        "Thread permissions for every thread: create {}, archive {}",
        permission_name(Operation::Create.current(cx)),
        permission_name(Operation::Archive.current(cx)),
    );
    if let Some(reason) = not_in_effect(AgentSettings::get_global(cx).thread_control) {
        name.push_str(". ");
        name.push_str(reason);
    }
    name
}

fn set_permission(operation: Operation, value: ThreadControlPermission, cx: &App) {
    update_settings_file(<dyn Fs>::global(cx), cx, move |settings, _| {
        operation.set(
            settings
                .agent
                .get_or_insert_default()
                .thread_control_permissions
                .get_or_insert_default(),
            value,
        );
    });
}

fn note(menu: ContextMenu, id: &'static str, text: &'static str) -> ContextMenu {
    menu.custom_row(move |_, _| {
        div()
            .id(id)
            .role(Role::Label)
            .aria_label(text)
            .max_w_72()
            .child(Label::new(text).size(LabelSize::Small).color(Color::Muted))
            .into_any_element()
    })
}

pub(super) fn render_thread_permissions_menu(cx: &App) -> impl IntoElement + use<> {
    let trigger = Button::new("thread-permissions-trigger", "Threads")
        .label_size(LabelSize::Small)
        .color(Color::Muted)
        .style(ButtonStyle::OutlinedCustom(gpui::transparent_black()))
        .tab_index(0isize)
        .aria_label(spoken_name(cx));
    div()
        .debug_selector(|| "thread-permissions-menu".into())
        .child(
            PopoverMenu::new("thread-permissions-menu")
                .trigger_with_tooltip(trigger, Tooltip::text("Thread Permissions"))
                .anchor(gpui::Anchor::BottomLeft)
                .offset(gpui::point(px(0.), px(-2.)))
                .menu(|window, cx| {
                    Some(ContextMenu::build(window, cx, |menu, _, cx| {
                        let mut menu = note(
                            menu.header("Thread permissions"),
                            "thread-permissions-scope",
                            "These apply to every thread, not just this one.",
                        );
                        if let Some(reason) =
                            not_in_effect(AgentSettings::get_global(cx).thread_control)
                        {
                            menu = note(menu, "thread-permissions-inactive", reason);
                        }
                        for (operation, header, labels) in [
                            (
                                Operation::Create,
                                "Agents may create threads",
                                ["Create: Deny", "Create: Ask", "Create: Allow"],
                            ),
                            (
                                Operation::Archive,
                                "Agents may archive or restore threads",
                                ["Archive: Deny", "Archive: Ask", "Archive: Allow"],
                            ),
                        ] {
                            let current = operation.current(cx);
                            menu = menu.separator().header(header);
                            for (value, label) in [
                                ThreadControlPermission::Deny,
                                ThreadControlPermission::Ask,
                                ThreadControlPermission::Allow,
                            ]
                            .into_iter()
                            .zip(labels)
                            {
                                menu = menu.toggleable_entry(
                                    label,
                                    current == value,
                                    IconPosition::Start,
                                    None,
                                    move |_, cx| set_permission(operation, value, cx),
                                );
                            }
                        }
                        menu
                    }))
                }),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use fs::FakeFs;
    use gpui::TestAppContext;
    use settings::SettingsStore;

    #[gpui::test]
    async fn permissions_are_read_and_written_without_touching_the_rest(cx: &mut TestAppContext) {
        let fs = FakeFs::new(cx.executor());
        fs.create_dir(paths::config_dir())
            .await
            .expect("config dir");
        fs.insert_file(
            paths::settings_file(),
            br#"{
  // Mine.
  "agent": { "thread_control_permissions": { "send_message": "deny" } }
}"#
            .to_vec(),
        )
        .await;
        cx.update(|cx| {
            let store = SettingsStore::test(cx);
            cx.set_global(store);
            <dyn Fs>::set_global(fs.clone(), cx);
            assert_eq!(
                spoken_name(cx),
                "Thread permissions for every thread: create Ask, archive Ask. \
                 Not in effect: thread control is off."
            );
            set_permission(Operation::Create, ThreadControlPermission::Allow, cx);
            set_permission(Operation::Archive, ThreadControlPermission::Deny, cx);
        });
        cx.run_until_parked();

        let written = fs.load(paths::settings_file()).await.expect("settings");
        assert!(written.contains("// Mine."), "{written}");
        assert!(written.contains(r#""send_message": "deny""#), "{written}");
        assert!(written.contains(r#""create_thread": "allow""#), "{written}");
        assert!(written.contains(r#""archive_thread": "deny""#), "{written}");
        assert!(!written.contains(r#""thread_control":"#), "{written}");
    }

    #[test]
    fn read_write_is_the_only_mode_in_which_they_apply() {
        assert!(not_in_effect(ThreadControlMode::Off).is_some());
        assert!(not_in_effect(ThreadControlMode::ReadOnly).is_some());
        assert!(not_in_effect(ThreadControlMode::ReadWrite).is_none());
    }
}
