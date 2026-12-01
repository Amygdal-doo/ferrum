//! The icon and colour of a tab's chip (chosen from the chip's menu, kept
//! per window in `gui-state`). Only the chip is coloured, not the tab.

use crate::sidebar::agents::program_name;
use ferrum_ui::components::IconName;
use ferrum_ui::gpui::{self, Hsla};
use ferrumterm_protocol::WindowInfo;

/// An icon offered for a tab: (key, label, icon).
pub type TabIcon = (&'static str, &'static str, IconName);

/// Icons offered for a tab, by group (Lucide, like the rest of Ferrum's
/// icons): (group, [(key, label, icon)]). Keys are saved; never rename one.
pub const ICON_GROUPS: &[(&str, &[TabIcon])] = &[
    (
        "Development",
        &[
            ("terminal", "Terminal", IconName::Terminal),
            ("code", "Code", IconName::Code),
            ("braces", "Braces", IconName::Braces),
            ("file-code", "Source file", IconName::FileCode),
            ("git", "Git", IconName::GitBranch),
            ("merge", "Merge", IconName::GitMerge),
            ("build", "Build", IconName::Hammer),
            ("wrench", "Tools", IconName::Wrench),
            ("debug", "Debug", IconName::Debug),
            ("test", "Tests", IconName::Flask),
            ("test-tube", "Test tube", IconName::TestTube),
            ("binary", "Binary", IconName::Binary),
            ("puzzle", "Plugin", IconName::Puzzle),
            ("logs", "Logs", IconName::File),
            ("notebook", "Notes", IconName::Notebook),
        ],
    ),
    (
        "Infrastructure",
        &[
            ("server", "Server", IconName::Server),
            ("database", "Database", IconName::DatabaseZap),
            ("box", "Container", IconName::Box),
            ("container", "Containers", IconName::Container),
            ("package", "Package", IconName::Package),
            ("layers", "Layers", IconName::Layers),
            ("network", "Network", IconName::Network),
            ("hard-drive", "Disk", IconName::HardDrive),
            ("cloud", "Cloud", IconName::Cloud),
            ("web", "Web", IconName::Public),
            ("wifi", "Wi-Fi", IconName::Wifi),
            ("cpu", "System", IconName::Cpu),
            ("monitor", "Monitor", IconName::Monitor),
            ("smartphone", "Mobile", IconName::Smartphone),
            ("apple", "Apple", IconName::Apple),
            ("activity", "Activity", IconName::Activity),
            ("dashboard", "Dashboard", IconName::Dashboard),
            ("chart", "Chart", IconName::ChartLine),
            ("shield", "Security", IconName::Shield),
            ("key", "Keys", IconName::Key),
            ("rocket", "Deploy", IconName::Rocket),
        ],
    ),
    (
        "Agents and people",
        &[
            ("agent", "Agent", IconName::Sparkle),
            ("bot", "Bot", IconName::Bot),
            ("brain", "Brain", IconName::Brain),
            ("users", "Team", IconName::Users),
            ("mail", "Mail", IconName::Mail),
            ("chat", "Chat", IconName::MessageSquare),
            ("calendar", "Calendar", IconName::Calendar),
            ("cart", "Shop", IconName::ShoppingCart),
            ("dollar", "Money", IconName::Dollar),
            ("book", "Docs", IconName::BookOpen),
            ("house", "Home", IconName::House),
        ],
    ),
    (
        "Fun",
        &[
            ("zap", "Fast", IconName::Zap),
            ("star", "Star", IconName::Star),
            ("flame", "Hot", IconName::Flame),
            ("heart", "Favourite", IconName::Heart),
            ("coffee", "Coffee", IconName::Coffee),
            ("music", "Music", IconName::Music),
            ("game", "Game", IconName::Gamepad),
            ("lightbulb", "Idea", IconName::Lightbulb),
            ("target", "Target", IconName::Target),
            ("trophy", "Trophy", IconName::Trophy),
            ("flag", "Flag", IconName::Flag),
            ("gem", "Gem", IconName::Gem),
            ("crown", "Crown", IconName::Crown),
            ("leaf", "Leaf", IconName::Leaf),
            ("sun", "Sun", IconName::Sun),
            ("moon", "Moon", IconName::Moon),
            ("snowflake", "Snow", IconName::Snowflake),
            ("anchor", "Anchor", IconName::Anchor),
            ("compass", "Compass", IconName::Compass),
            ("pin", "Pin", IconName::MapPin),
            ("camera", "Camera", IconName::Camera),
            ("palette", "Design", IconName::Palette),
            ("feather", "Feather", IconName::Feather),
            ("telescope", "Research", IconName::Telescope),
            ("cat", "Cat", IconName::Cat),
            ("dog", "Dog", IconName::Dog),
            ("ghost", "Ghost", IconName::Ghost),
            ("skull", "Danger", IconName::Skull),
        ],
    ),
];

/// Every icon of [`ICON_GROUPS`].
pub fn icons() -> impl Iterator<Item = &'static TabIcon> {
    ICON_GROUPS.iter().flat_map(|(_, icons)| icons.iter())
}

/// Colours offered for a tab: (key, label, `0xRRGGBB`).
pub const COLORS: [(&str, &str, u32); 9] = [
    ("gray", "Gray", 0x8b8b90),
    ("blue", "Blue", 0x4c8bf5),
    ("green", "Green", 0x3dd68c),
    ("yellow", "Yellow", 0xf0b43c),
    ("orange", "Orange", 0xe8743b),
    ("red", "Red", 0xf2555a),
    ("purple", "Purple", 0xa970ff),
    ("teal", "Teal", 0x3fb8a0),
    ("pink", "Pink", 0xf06ba8),
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabStyle {
    /// A key of [`ICONS`].
    pub icon: String,
    /// A key of [`COLORS`].
    pub color: String,
}

impl Default for TabStyle {
    fn default() -> Self {
        Self {
            icon: "terminal".into(),
            color: "gray".into(),
        }
    }
}

impl TabStyle {
    /// The logo of the agent a tab runs (Claude, Codex, Gemini, Qwen…): the
    /// one the server sees in its foreground, else the program it started.
    #[must_use]
    pub fn agent_logo(window: &WindowInfo) -> Option<ferrum_ui::AgentLogo> {
        let block = window
            .blocks
            .iter()
            .find(|b| b.id == window.focused)
            .or(window.blocks.first())?;
        block
            .agent
            .as_deref()
            .and_then(ferrum_ui::AgentLogo::for_program)
            .or_else(|| program_name(&block.command).and_then(ferrum_ui::AgentLogo::for_program))
    }

    /// The default for a tab nobody styled: an agent gets ✳ in orange, an
    /// SSH session a server in blue, a shell `>_` in gray.
    #[must_use]
    pub fn auto(window: &WindowInfo) -> Self {
        let block = window
            .blocks
            .iter()
            .find(|b| b.id == window.focused)
            .or(window.blocks.first());
        let (icon, color) = match block {
            Some(b) if crate::sidebar::agents::runs_agent(b) => ("agent", "orange"),
            Some(b) if program_name(&b.command) == Some("ssh") => ("server", "blue"),
            _ => ("terminal", "gray"),
        };
        Self {
            icon: icon.into(),
            color: color.into(),
        }
    }

    /// From saved keys; unknown keys fall back to the defaults.
    #[must_use]
    pub fn parse(icon: Option<&str>, color: Option<&str>) -> Option<Self> {
        let d = Self::default();
        Some(Self {
            icon: icon
                .filter(|i| icons().any(|(k, ..)| k == i))
                .map_or(d.icon, str::to_owned),
            color: color
                .filter(|c| COLORS.iter().any(|(k, ..)| k == c))
                .map_or(d.color, str::to_owned),
        })
    }

    #[must_use]
    pub fn icon_name(&self) -> IconName {
        icons()
            .find(|(k, ..)| *k == self.icon)
            .map_or(IconName::Terminal, |(.., i)| *i)
    }

    #[must_use]
    pub fn hsla(&self) -> Hsla {
        let rgb = COLORS
            .iter()
            .find(|(k, ..)| *k == self.color)
            .map_or(0x8b8b90, |(.., c)| *c);
        gpui::rgb(rgb).into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_keys_fall_back() {
        let s = TabStyle::parse(Some("nope"), Some("red")).expect("style");
        assert_eq!(s.icon, "terminal");
        assert_eq!(s.color, "red");
        assert_eq!(s.icon_name(), IconName::Terminal);
    }

    #[test]
    fn icon_keys_are_unique() {
        let keys: std::collections::HashSet<_> = icons().map(|(k, ..)| k).collect();
        assert_eq!(keys.len(), icons().count());
    }
}
