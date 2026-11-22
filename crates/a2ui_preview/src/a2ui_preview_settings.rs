use settings::settings_content::{A2uiAutoOpen, SettingsContent};
use settings::{RegisterSetting, Settings};

/// The settings for the A2UI preview.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, RegisterSetting)]
pub struct A2uiPreviewSettings {
    /// When the preview of an `*.a2ui.jsonl` file opens without being asked for.
    pub auto_open: A2uiAutoOpen,
}

impl Settings for A2uiPreviewSettings {
    fn from_settings(content: &SettingsContent) -> Self {
        let content = content.a2ui_preview.clone().unwrap_or_default();
        Self {
            auto_open: content.auto_open.unwrap_or_default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use settings::settings_content::RootUserSettings;

    use super::*;

    fn settings_with_auto_open(auto_open: Option<A2uiAutoOpen>) -> A2uiPreviewSettings {
        let content = SettingsContent {
            a2ui_preview: Some(settings::settings_content::A2uiPreviewSettingsContent {
                auto_open,
            }),
            ..Default::default()
        };
        A2uiPreviewSettings::from_settings(&content)
    }

    #[test]
    fn missing_section_defaults_to_on_create() {
        let settings = A2uiPreviewSettings::from_settings(&SettingsContent::default());

        assert_eq!(settings.auto_open, A2uiAutoOpen::OnCreate);
    }

    #[test]
    fn missing_auto_open_defaults_to_on_create() {
        assert_eq!(
            settings_with_auto_open(None).auto_open,
            A2uiAutoOpen::OnCreate
        );
    }

    #[test]
    fn each_auto_open_value_is_read() {
        for value in [
            A2uiAutoOpen::Off,
            A2uiAutoOpen::OnOpen,
            A2uiAutoOpen::OnCreate,
        ] {
            assert_eq!(settings_with_auto_open(Some(value)).auto_open, value);
        }
    }

    #[test]
    fn auto_open_values_are_snake_case_in_json() {
        let parsed = ["\"off\"", "\"on_open\"", "\"on_create\""]
            .map(serde_json::from_str::<A2uiAutoOpen>)
            .into_iter()
            .collect::<Result<Vec<_>, _>>()
            .ok();

        assert_eq!(
            parsed,
            Some(vec![
                A2uiAutoOpen::Off,
                A2uiAutoOpen::OnOpen,
                A2uiAutoOpen::OnCreate
            ])
        );
        assert!(serde_json::from_str::<A2uiAutoOpen>("\"always\"").is_err());
    }

    #[test]
    fn default_settings_file_sets_on_create() {
        let content = SettingsContent::parse_json_with_comments(include_str!(
            "../../../assets/settings/default.json"
        ));

        assert_eq!(
            content
                .ok()
                .map(|content| A2uiPreviewSettings::from_settings(&content).auto_open),
            Some(A2uiAutoOpen::OnCreate)
        );
    }
}
