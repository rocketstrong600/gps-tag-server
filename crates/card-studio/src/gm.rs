//! The Gamemaster's part of the cards, for the pages Flow has for them: the
//! proof waiting for a ruling, each team's hand, and a game's packs and
//! settings.
mod hands;
mod packs;
mod review;
mod settings;

pub use hands::{hand_address, hands_tab};
pub use packs::AdminGamePacksPanel;
pub use review::AdminReviewPanel;
pub use settings::AdminGameSettingsPanel;
