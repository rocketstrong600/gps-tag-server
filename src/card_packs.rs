//! Re-exported Card Pack schema & validation from the shared `card-studio` crate.
pub use card_studio::schema::*;

/// Read what the card code needs to know about GPS Tag, before anything reads a card.
#[cfg(feature = "ssr")]
pub fn install_card_game() {
    use card_studio::card_game::{install, CardGame};
    install(CardGame::parse(include_str!("../card-game.toml")).expect("card-game.toml"));
}
