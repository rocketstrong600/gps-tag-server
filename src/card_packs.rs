//! Re-exported Card Pack schema & validation from the shared `card-studio` crate.
pub use card_studio::schema::*;

/// Read GPS Tag's card types, before anything reads a card.
#[cfg(feature = "ssr")]
pub fn install_card_types() {
    use card_studio::card_type::{install, CardTypes};
    install(CardTypes::parse(include_str!("../card-types.toml")).expect("card-types.toml"));
}
