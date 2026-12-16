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

pub(crate) struct MenuItem<Action> {
    number: usize,
    entry: MenuEntry<Action>,
}

impl<Action> MenuItem<Action> {
    pub(crate) fn number(&self) -> usize {
        self.number
    }

    pub(crate) fn description(&self) -> &str {
        &self.entry.description
    }

    pub(crate) fn availability(&self) -> Availability {
        self.entry.availability
    }
}

pub(crate) struct Menu<Action> {
    prompt: String,
    items: Vec<MenuItem<Action>>,
}

impl<Action> Menu<Action> {
    /// Order assigns one-based numbers. A hidden slot retains its number so
    /// later choices do not change when session-dependent options disappear.
    pub(crate) fn new(
        prompt: impl Into<String>,
        entries: impl IntoIterator<Item = Option<MenuEntry<Action>>>,
    ) -> Self {
        let items = entries
            .into_iter()
            .enumerate()
            .filter_map(|(index, entry)| {
                entry.map(|entry| MenuItem {
                    number: index + 1,
                    entry,
                })
            })
            .collect();
        Self {
            prompt: prompt.into(),
            items,
        }
    }

    pub(crate) fn prompt(&self) -> &str {
        &self.prompt
    }

    pub(crate) fn items(&self) -> impl Iterator<Item = &MenuItem<Action>> {
        self.items.iter()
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
        self.items
            .iter()
            .find(|item| item.number == number && item.availability().is_available())
            .map(|item| &item.entry.action)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        cardano::AssetId,
        conversation::{UserAction, main_menu},
    };

    #[derive(Debug, PartialEq, Eq)]
    enum AssetAction {
        Select(AssetId),
        Back,
    }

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

        assert_eq!(asset_menu.prompt(), "Choose an asset:");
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
