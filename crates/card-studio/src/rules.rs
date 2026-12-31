//! Game rules that don't need a database: mystery odds and draws, draw-time
//! variables and payouts. The Card Lab and the game server both call
//! these, so a preview and the real outcome can't disagree.
//!
//! Anything random takes `&mut impl Rng`. The server passes an OS-seeded
//! generator and tests pass a seeded one.
mod payout;
mod shop;
mod vars;

pub use payout::{CardGrant, Payout, PayoutError};
pub use shop::{
    MysteryDraw, OddsBands, MysteryStep, DeckEntry, RarityBand, RiskBand, ShopError, MysteryOdds,
    MAX_MYSTERY_STEPS,
};
pub use vars::{roll_vars, Pattern, PatternError};

/// Cards for tests, written the way packs write them.
#[cfg(test)]
pub(crate) fn test_card(card: serde_json::Value) -> crate::schema::CardDef {
    let mut base = serde_json::json!({ "id": "card", "kind": "challenge", "template": "t", "title": "Card", "body": "" });
    base.as_object_mut()
        .unwrap()
        .extend(card.as_object().unwrap().clone());
    serde_json::from_value(base).expect("test card")
}
