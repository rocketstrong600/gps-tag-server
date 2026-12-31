//! The Gamemaster's part of the cards, for the pages Flow has for them: the
//! proof waiting for a ruling, each team's hand, a game's packs and settings, and
//! Card Studio.
mod hands;
mod packs;
mod review;
mod settings;
mod studio;

pub use hands::{hand_address, hands_tab};
pub use packs::AdminGamePacksPanel;
pub use review::AdminReviewPanel;
pub use settings::AdminGameSettingsPanel;
pub use studio::AdminPacksPage;
