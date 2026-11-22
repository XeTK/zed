//! Series colours come from the active theme's player colours, so charts follow light and dark
//! themes without any colour of their own.

use gpui::{App, Hsla};
use ui::prelude::*;

/// The colour for series `index`. The theme lists its player colours in order, and the list
/// repeats when there are more series than colours.
pub fn series_palette(cx: &App, index: usize) -> Hsla {
    let theme = cx.theme();
    let players = &theme.players().0;
    match index
        .checked_rem(players.len())
        .and_then(|position| players.get(position))
    {
        Some(player) => player.cursor,
        None => theme.colors().text,
    }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::*;

    fn init(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let settings_store = settings::SettingsStore::test(cx);
            cx.set_global(settings_store);
            theme_settings::init(theme::LoadThemes::JustBase, cx);
        });
    }

    #[gpui::test]
    fn scenario_series_colours_come_from_the_theme_and_wrap_around(cx: &mut TestAppContext) {
        init(cx);
        cx.update(|cx| {
            let players = cx.theme().players().0.clone();
            assert!(!players.is_empty(), "the theme has player colours");
            for (index, player) in players.iter().enumerate() {
                assert_eq!(series_palette(cx, index), player.cursor);
            }
            assert_eq!(series_palette(cx, players.len()), players[0].cursor);
            assert_eq!(
                series_palette(cx, players.len() * 3 + 1),
                players[1 % players.len()].cursor
            );
        });
    }

    #[gpui::test]
    fn a_huge_series_index_does_not_overflow(cx: &mut TestAppContext) {
        init(cx);
        cx.update(|cx| {
            let expected = cx.theme().players().0[usize::MAX % cx.theme().players().0.len()].cursor;
            assert_eq!(series_palette(cx, usize::MAX), expected);
        });
    }
}
