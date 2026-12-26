//! The tabs of the settings window. Apart from it, so that their order can be tested on every system.

#[derive(Clone, Copy, Debug, PartialEq, Hash)]
pub enum Tab {
    General,
    Windows,
    Dim,
}

impl Tab {
    /// From the top of the list down.
    pub const ALL: [Tab; 3] = [Tab::General, Tab::Windows, Tab::Dim];

    pub fn label(self) -> &'static str {
        match self {
            Tab::General => "全般",
            Tab::Windows => "ウィンドウ管理",
            Tab::Dim => "ディスプレイの減光",
        }
    }

    /// The tab below this one, or the first one after the last.
    pub fn next(self) -> Self {
        self.down(1)
    }

    /// The tab above this one, or the last one before the first.
    pub fn previous(self) -> Self {
        self.down(Self::ALL.len() - 1)
    }

    fn down(self, steps: usize) -> Self {
        Self::ALL[(self as usize + steps) % Self::ALL.len()]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tabs_are_listed_in_order_from_the_general_one() {
        assert_eq!(Tab::ALL.map(Tab::label), ["全般", "ウィンドウ管理", "ディスプレイの減光"]);
    }

    #[test]
    fn next_goes_down_the_list_and_from_the_last_tab_to_the_first() {
        assert_eq!([Tab::General, Tab::Windows, Tab::Dim].map(Tab::next), [Tab::Windows, Tab::Dim, Tab::General]);
    }

    #[test]
    fn previous_goes_up_the_list_and_from_the_first_tab_to_the_last() {
        assert_eq!([Tab::Dim, Tab::Windows, Tab::General].map(Tab::previous), [Tab::Windows, Tab::General, Tab::Dim]);
    }
}
