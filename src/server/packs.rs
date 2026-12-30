//! GPS Tag's packs, kept as Cards keeps them, and the one a new installation gets.
pub use card_studio::storage::*;

pub fn ensure_starter_pack(packs_dir: &str) {
    let starter = StarterPack {
        manifest: include_str!("../starter_pack/pack.toml").into(),
        cards: include_str!("../starter_pack/cards.toml").into(),
    };
    card_studio::storage::ensure_starter_pack(packs_dir, &starter);
}
