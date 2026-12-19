//! Typed choices shared by input resolution and presentation.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Availability {
    Available,
    Unavailable(&'static str),
    Todo(&'static str),
}

impl Availability {
    pub(crate) fn is_available(self) -> bool {
        matches!(self, Self::Available)
    }
}

pub(crate) struct MenuEntry<Action> {
    pub action: Action,
    pub description: String,
    pub availability: Availability,
}

pub(crate) struct Menu<Action> {
    pub prompt: &'static str,
    // Hidden slots keep their numbers when the participant verifies an address.
    entries: Vec<Option<MenuEntry<Action>>>,
}

impl<Action> Menu<Action> {
    pub(crate) fn new(
        prompt: &'static str,
        entries: impl IntoIterator<Item = Option<MenuEntry<Action>>>,
    ) -> Self {
        Self {
            prompt,
            entries: entries.into_iter().collect(),
        }
    }

    pub(crate) fn items(&self) -> impl Iterator<Item = (usize, &MenuEntry<Action>)> {
        self.entries
            .iter()
            .enumerate()
            .filter_map(|(index, entry)| Some((index + 1, entry.as_ref()?)))
    }

    pub(crate) fn resolve(&self, input: &str) -> Option<&Action> {
        let input = input.trim();
        if input.is_empty()
            || input.starts_with('0')
            || !input.bytes().all(|byte| byte.is_ascii_digit())
        {
            return None;
        }
        let number = input.parse::<usize>().ok()?;
        let entry = self.entries.get(number.checked_sub(1)?)?.as_ref()?;
        entry.availability.is_available().then_some(&entry.action)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        cardano::AssetId,
        conversation::{AssetAction, UserAction, main_menu},
    };

    #[test]
    fn independent_menus_resolve_numbers_to_their_own_action_types() {
        let first = AssetId::new(&[1; 28], b"first").unwrap();
        let second = AssetId::new(&[1; 28], b"second").unwrap();
        let asset_menu = Menu::new(
            "Choose an asset:",
            [
                Some(MenuEntry {
                    action: AssetAction::Select(first.clone()),
                    description: "First asset: 10".into(),
                    availability: Availability::Available,
                }),
                Some(MenuEntry {
                    action: AssetAction::Select(second.clone()),
                    description: "Second asset: 20".into(),
                    availability: Availability::Available,
                }),
                Some(MenuEntry {
                    action: AssetAction::Back,
                    description: "Back to main menu".into(),
                    availability: Availability::Available,
                }),
            ],
        );

        assert_eq!(asset_menu.prompt, "Choose an asset:");
        assert_eq!(asset_menu.resolve("1"), Some(&AssetAction::Select(first)));
        assert_eq!(asset_menu.resolve("2"), Some(&AssetAction::Select(second)));
        assert_eq!(asset_menu.resolve("3"), Some(&AssetAction::Back));
        assert_eq!(asset_menu.resolve("4"), None);
        assert_eq!(
            main_menu(false).resolve("1"),
            Some(&UserAction::ViewHeadStatus)
        );
    }

    #[test]
    fn empty_menu_has_no_resolvable_choices() {
        let menu = Menu::<AssetAction>::new("No assets available", []);
        assert_eq!(menu.items().count(), 0);
        assert_eq!(menu.resolve("1"), None);
    }
}
