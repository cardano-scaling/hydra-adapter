//! Typed choices shared by input resolution and presentation.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Availability<Action> {
    Available(Action),
    Unavailable(&'static str),
    Todo(&'static str),
}

pub(super) struct MenuEntry<Action> {
    pub description: String,
    pub availability: Availability<Action>,
}

pub(super) struct Menu<Action> {
    pub prompt: &'static str,
    // Hidden slots keep their numbers when the participant verifies an address.
    entries: Vec<Option<MenuEntry<Action>>>,
}

impl<Action> Menu<Action> {
    pub(super) fn new(
        prompt: &'static str,
        entries: impl IntoIterator<Item = Option<MenuEntry<Action>>>,
    ) -> Self {
        Self {
            prompt,
            entries: entries.into_iter().collect(),
        }
    }

    pub(super) fn into_items(self) -> impl Iterator<Item = (usize, MenuEntry<Action>)> {
        self.entries
            .into_iter()
            .enumerate()
            .filter_map(|(index, entry)| Some((index + 1, entry?)))
    }

    pub(super) fn resolve(&self, input: &str) -> Option<Action>
    where
        Action: Copy,
    {
        let input = input.trim();
        if input.is_empty()
            || input.starts_with('0')
            || !input.bytes().all(|byte| byte.is_ascii_digit())
        {
            return None;
        }
        let number = input.parse::<usize>().ok()?;
        let entry = self.entries.get(number.checked_sub(1)?)?.as_ref()?;
        match entry.availability {
            Availability::Available(action) => Some(action),
            Availability::Unavailable(_) | Availability::Todo(_) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        cardano::AssetId,
        conversation::{AssetAction, MenuDecision, main_menu},
    };

    #[test]
    fn independent_menus_resolve_numbers_to_their_own_action_types() {
        let first = AssetId::new(&[1; 28], b"first").unwrap();
        let second = AssetId::new(&[1; 28], b"second").unwrap();
        let asset_menu = Menu::new(
            "Choose an asset:",
            [
                Some(MenuEntry {
                    description: "First asset: 10".into(),
                    availability: Availability::Available(AssetAction::Select(&first, 10)),
                }),
                Some(MenuEntry {
                    description: "Second asset: 20".into(),
                    availability: Availability::Available(AssetAction::Select(&second, 20)),
                }),
                Some(MenuEntry {
                    description: "Back to main menu".into(),
                    availability: Availability::Available(AssetAction::Back),
                }),
            ],
        );

        assert_eq!(asset_menu.prompt, "Choose an asset:");
        assert_eq!(
            asset_menu.resolve("1"),
            Some(AssetAction::Select(&first, 10))
        );
        assert_eq!(
            asset_menu.resolve("2"),
            Some(AssetAction::Select(&second, 20))
        );
        assert_eq!(asset_menu.resolve("3"), Some(AssetAction::Back));
        assert_eq!(asset_menu.resolve("4"), None);
        assert_eq!(
            main_menu(false).resolve("1"),
            Some(MenuDecision::ViewHeadStatus)
        );
    }

    #[test]
    fn empty_menu_has_no_resolvable_choices() {
        let menu = Menu::<AssetAction>::new("No assets available", []);
        assert_eq!(menu.resolve("1"), None);
        assert_eq!(menu.into_items().count(), 0);
    }
}
