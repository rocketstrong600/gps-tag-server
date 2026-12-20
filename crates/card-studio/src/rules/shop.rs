//! The Risky Curse Shop (`docs/CARD_PACKS.md` §6). Spending more shifts the
//! draw toward rarer curses and raises the chance the purchase backfires.
use rand::Rng;
use serde::{Deserialize, Serialize};

use crate::schema::{CardDef, CardKind, TeamRole};

/// A game's Curse Shop numbers, fixed once the game starts.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct ShopSettings {
    pub min_curse_cost: i64,
    /// How much overpay counts as one unit of `overpay`.
    pub curse_spend_scale: i64,
    pub curse_rarity_floor: f64,
    pub curse_rarity_sigma: f64,
    pub curse_backfire_base: f64,
    pub curse_backfire_max: f64,
    pub curse_backfire_rate: f64,
}

impl Default for ShopSettings {
    fn default() -> Self {
        Self {
            min_curse_cost: 50,
            curse_spend_scale: 100,
            curse_rarity_floor: 20.0,
            curse_rarity_sigma: 22.0,
            curse_backfire_base: 0.08,
            curse_backfire_max: 0.70,
            curse_backfire_rate: 1.0,
        }
    }
}

impl ShopSettings {
    /// Spend above the minimum, in units of `curse_spend_scale`.
    fn overpay(&self, spend: i64) -> f64 {
        (spend - self.min_curse_cost).max(0) as f64 / self.curse_spend_scale.max(1) as f64
    }

    /// The rarity the draw centres on: `rarity_floor` at the minimum spend,
    /// approaching 100 as the spend grows.
    pub fn rarity_centre(&self, spend: i64) -> f64 {
        let floor = self.curse_rarity_floor;
        floor + (100.0 - floor) * (1.0 - (-self.overpay(spend)).exp())
    }

    /// Probability that a purchase at `spend` backfires on the buyer.
    pub fn backfire_chance(&self, spend: i64) -> f64 {
        let (base, max) = (self.curse_backfire_base, self.curse_backfire_max);
        let grown = 1.0 - (-self.overpay(spend) * self.curse_backfire_rate).exp();
        (base + (max - base) * grown).clamp(0.0, 1.0)
    }

    /// Draw weight of a curse with `copies_left` copies still in the deck.
    pub fn weight(&self, rarity: u8, copies_left: u32, spend: i64) -> f64 {
        self.log_weight(rarity, copies_left, spend)
            .map_or(0.0, f64::exp)
    }

    /// The weight's natural log. Draws compare log weights, so a curse far from
    /// the centre never underflows to a zero chance while it has copies left.
    fn log_weight(&self, rarity: u8, copies_left: u32, spend: i64) -> Option<f64> {
        (copies_left > 0).then(|| {
            let distance = f64::from(rarity) - self.rarity_centre(spend);
            let sigma = self.curse_rarity_sigma;
            f64::from(copies_left).ln() - distance * distance / (2.0 * sigma * sigma)
        })
    }

    /// Each curse's chance of being drawn at `spend`. Empty when nothing is left.
    fn distribution<'d, 'c, K>(
        &self,
        spend: i64,
        pool: impl Iterator<Item = &'d DeckEntry<'c, K>>,
    ) -> Vec<(&'d DeckEntry<'c, K>, f64)>
    where
        'c: 'd,
    {
        let logs: Vec<_> = pool
            .filter_map(|e| Some((e, self.log_weight(e.rarity(), e.copies_left, spend)?)))
            .collect();
        let top = logs
            .iter()
            .map(|(_, l)| *l)
            .fold(f64::NEG_INFINITY, f64::max);
        // Scaled against the likeliest curse, which gets exactly 1, so the total
        // is at least 1 before normalising.
        let scaled: Vec<_> = logs
            .into_iter()
            .map(|(e, l)| (e, (l - top).exp()))
            .collect();
        let total: f64 = scaled.iter().map(|(_, w)| w).sum();
        scaled.into_iter().map(|(e, w)| (e, w / total)).collect()
    }

    /// The same draw with no chance of backfiring, for risk-free curse rewards.
    pub fn risk_free(self) -> Self {
        Self {
            curse_backfire_base: 0.0,
            curse_backfire_max: 0.0,
            ..self
        }
    }

    /// The formula's bands for `spend` alone, before the deck is known. Use
    /// [`Self::preview`] when it is.
    pub fn odds(&self, spend: i64) -> CurseOdds {
        CurseOdds {
            rarity: RarityBand::of(self.rarity_centre(spend)),
            risk: RiskBand::of(self.backfire_chance(spend)),
        }
    }

    /// What the shop shows for `spend` given the live draw pile: the band of the
    /// rarity a draw would likely give, and the real backfire risk, which is none
    /// when nothing left can hit the buyer. Only the bands reach players, never
    /// the pile. `None` when the pile is out of curses.
    pub fn preview<K>(
        &self,
        spend: i64,
        buyer: TeamRole,
        deck: &[DeckEntry<'_, K>],
    ) -> Option<CurseOdds> {
        let spend = spend.max(self.min_curse_cost);
        let draw = self.distribution(spend, curses(deck));
        if draw.is_empty() {
            return None;
        }
        let likely = draw
            .iter()
            .map(|(e, share)| share * f64::from(e.rarity()))
            .sum();
        let can_backfire = curses(deck).any(|e| e.can_hit_buyer && e.card.backfire_eligible(buyer));
        Some(CurseOdds {
            rarity: RarityBand::of(likely),
            risk: RiskBand::of(if can_backfire {
                self.backfire_chance(spend)
            } else {
                0.0
            }),
        })
    }

    /// Buy one mystery curse. The backfire roll comes first; a backfire draws only
    /// curses that can hit the buyer, and if none are left the purchase goes
    /// ahead as a normal draw. Both draws use the same spend weighting.
    pub fn draw_curse<K: Copy>(
        &self,
        spend: i64,
        buyer: TeamRole,
        deck: &[DeckEntry<'_, K>],
        rng: &mut impl Rng,
    ) -> Result<CurseDraw<K>, ShopError> {
        if spend < self.min_curse_cost {
            return Err(ShopError::BelowMinimum(self.min_curse_cost));
        }
        if rng.random_bool(self.backfire_chance(spend)) {
            let eligible = curses(deck).filter(|e| e.can_hit_buyer && e.card.backfire_eligible(buyer));
            if let Some(entry) = pick(self.distribution(spend, eligible), rng) {
                return Ok(CurseDraw::Backfire(entry.key));
            }
        }
        pick(self.distribution(spend, curses(deck)), rng)
            .map(|entry| CurseDraw::Curse(entry.key))
            .ok_or(ShopError::OutOfStock)
    }

    /// Problems that would make the shop misbehave, for Game Setup to refuse.
    pub fn validate(&self) -> Result<(), String> {
        let floats = [
            self.curse_rarity_floor,
            self.curse_rarity_sigma,
            self.curse_backfire_base,
            self.curse_backfire_max,
            self.curse_backfire_rate,
        ];
        let problem = if floats.iter().any(|v| !v.is_finite()) {
            "Curse Shop numbers must be finite"
        } else if self.min_curse_cost < 0 {
            "The minimum curse cost can't be negative"
        } else if self.curse_spend_scale <= 0 {
            "The spend scale must be above zero"
        } else if !(1.0..=100.0).contains(&self.curse_rarity_floor) {
            "The rarity floor must be between 1 and 100"
        } else if self.curse_rarity_sigma <= 0.0 {
            "The rarity spread must be above zero"
        } else if !(0.0 <= self.curse_backfire_base
            && self.curse_backfire_base <= self.curse_backfire_max
            && self.curse_backfire_max <= 1.0)
        {
            "Backfire chances must satisfy 0 ≤ base ≤ max ≤ 1"
        } else if self.curse_backfire_rate < 0.0 {
            "The backfire growth rate can't be negative"
        } else {
            return Ok(());
        };
        Err(problem.into())
    }
}

/// Curses in the pile with copies left.
fn curses<'d, 'c, K>(
    deck: &'d [DeckEntry<'c, K>],
) -> impl Iterator<Item = &'d DeckEntry<'c, K>> + Clone {
    deck.iter()
        .filter(|e| e.card.kind == CardKind::Curse && e.copies_left > 0)
}

/// One curse definition in the live draw pile.
#[derive(Clone, Copy, Debug)]
pub struct DeckEntry<'a, K> {
    /// The caller's handle for this card, returned by the draw.
    pub key: K,
    pub card: &'a CardDef,
    /// Copies in the draw pile. Copies held by teams or in play don't count.
    pub copies_left: u32,
    /// Whether a backfire could work on the buyer as things stand: the same
    /// curse isn't already on them, and what it picks at random exists.
    pub can_hit_buyer: bool,
}

impl<K> DeckEntry<'_, K> {
    /// Curses always have a rarity once validated; treat a missing one as the commonest.
    fn rarity(&self) -> u8 {
        self.card.rarity.unwrap_or(1)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CurseDraw<K> {
    /// A playable curse for the buyer's inventory.
    Curse(K),
    /// A curse that applies to the buyer straight away. No playable card.
    Backfire(K),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShopError {
    BelowMinimum(i64),
    OutOfStock,
}

impl std::fmt::Display for ShopError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::BelowMinimum(min) => write!(f, "The minimum spend is ${min}."),
            Self::OutOfStock => f.write_str("There are no curses left to draw."),
        }
    }
}

impl std::error::Error for ShopError {}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CurseOdds {
    pub rarity: RarityBand,
    pub risk: RiskBand,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum RarityBand {
    Common,
    Uncommon,
    Rare,
    VeryRare,
}

impl RarityBand {
    fn of(centre: f64) -> Self {
        match centre {
            c if c < 35.0 => Self::Common,
            c if c < 55.0 => Self::Uncommon,
            c if c < 75.0 => Self::Rare,
            _ => Self::VeryRare,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Common => "Common",
            Self::Uncommon => "Uncommon",
            Self::Rare => "Rare",
            Self::VeryRare => "Very rare",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum RiskBand {
    /// Nothing left in the deck can backfire on the buyer.
    None,
    Low,
    Moderate,
    High,
    VeryHigh,
}

impl RiskBand {
    fn of(chance: f64) -> Self {
        match chance {
            p if p <= 0.0 => Self::None,
            p if p < 0.15 => Self::Low,
            p if p < 0.35 => Self::Moderate,
            p if p < 0.50 => Self::High,
            _ => Self::VeryHigh,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::None => "No",
            Self::Low => "Low",
            Self::Moderate => "Moderate",
            Self::High => "High",
            Self::VeryHigh => "Very high",
        }
    }
}

/// Pick from a distribution whose shares sum to 1. The last item absorbs any
/// rounding left over. `None` when the distribution is empty.
fn pick<T>(distribution: Vec<(T, f64)>, rng: &mut impl Rng) -> Option<T> {
    let mut ticket: f64 = rng.random();
    let last = distribution.len().checked_sub(1)?;
    for (i, (item, share)) in distribution.into_iter().enumerate() {
        if ticket < share || i == last {
            return Some(item);
        }
        ticket -= share;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::test_card;
    use rand::{rngs::StdRng, SeedableRng};

    fn curse(id: &str, rarity: u8, target: &str, can_backfire: bool) -> CardDef {
        test_card(serde_json::json!({
            "id": id,
            "kind": "curse",
            "rarity": rarity,
            "can_backfire": can_backfire,
            "targeting": { "target": target },
        }))
    }

    #[test]
    fn odds_follow_the_documented_curve_and_bands() {
        let shop = ShopSettings::default();
        assert_eq!(shop.rarity_centre(50), 20.0);
        assert!((shop.backfire_chance(50) - 0.08).abs() < 1e-12);
        // One full unit of overpay: 1 - e^-1 of the way to the ceiling.
        let shift = 1.0 - (-1.0f64).exp();
        assert!((shop.rarity_centre(150) - (20.0 + 80.0 * shift)).abs() < 1e-9);
        assert!(shop.backfire_chance(1_000_000) <= 0.70);
        // Spending below the minimum previews like the minimum.
        assert_eq!(shop.odds(0), shop.odds(50));
        assert_eq!(
            shop.odds(50),
            CurseOdds {
                rarity: RarityBand::Common,
                risk: RiskBand::Low
            }
        );
        assert_eq!(shop.odds(5_000).rarity, RarityBand::VeryRare);
        assert_eq!(shop.odds(5_000).risk, RiskBand::VeryHigh);
        // Bands only ever climb with spend.
        let mut previous = shop.odds(50);
        for spend in (50..1_000).step_by(5) {
            let odds = shop.odds(spend);
            assert!(
                odds.rarity >= previous.rarity && odds.risk >= previous.risk,
                "{spend}"
            );
            previous = odds;
        }
    }

    #[test]
    fn weight_scales_with_stock_and_peaks_at_the_centre() {
        let shop = ShopSettings::default();
        assert_eq!(shop.weight(20, 0, 50), 0.0);
        assert!((shop.weight(20, 3, 50) - 3.0).abs() < 1e-12);
        assert!(shop.weight(20, 1, 50) > shop.weight(80, 1, 50));
        assert!(shop.weight(80, 1, 1_000) > shop.weight(20, 1, 1_000));
    }

    #[test]
    fn draws_respect_minimum_stock_and_backfire_eligibility() {
        let shop = ShopSettings::default();
        let fragile = curse("fragile", 60, "hunted", true);
        let lethargy = curse("lethargy", 40, "hunter", true);
        let opted_out = curse("stranded", 30, "any_team", false);
        let deck = [
            DeckEntry {
                key: "fragile",
                card: &fragile,
                copies_left: 2,
                can_hit_buyer: true,
            },
            DeckEntry {
                key: "lethargy",
                card: &lethargy,
                copies_left: 1,
                can_hit_buyer: true,
            },
            DeckEntry {
                key: "stranded",
                card: &opted_out,
                copies_left: 1,
                can_hit_buyer: true,
            },
        ];
        let mut rng = StdRng::seed_from_u64(7);
        assert_eq!(
            shop.draw_curse(49, TeamRole::Hunter, &deck, &mut rng),
            Err(ShopError::BelowMinimum(50))
        );
        // A certain backfire on a Hunter can only be Lethargy.
        let always = ShopSettings {
            curse_backfire_base: 1.0,
            curse_backfire_max: 1.0,
            ..shop
        };
        for _ in 0..200 {
            assert_eq!(
                always.draw_curse(50, TeamRole::Hunter, &deck, &mut rng),
                Ok(CurseDraw::Backfire("lethargy"))
            );
        }
        // With nothing that can hit the buyer, a backfire becomes a normal draw.
        let only_hunted = [deck[0], deck[2]];
        for _ in 0..200 {
            assert!(matches!(
                always.draw_curse(50, TeamRole::Hunter, &only_hunted, &mut rng),
                Ok(CurseDraw::Curse(_))
            ));
        }
        // Nor can a curse the buyer already has on them.
        let mut cursed = deck;
        cursed[1].can_hit_buyer = false;
        assert_eq!(
            always.preview(50, TeamRole::Hunter, &cursed).unwrap().risk,
            RiskBand::None
        );
        assert!(matches!(
            always.draw_curse(50, TeamRole::Hunter, &cursed, &mut rng),
            Ok(CurseDraw::Curse(_))
        ));
        let empty = deck.map(|e| DeckEntry {
            copies_left: 0,
            ..e
        });
        assert_eq!(
            shop.draw_curse(50, TeamRole::Hunter, &empty, &mut rng),
            Err(ShopError::OutOfStock)
        );
    }

    #[test]
    fn draws_follow_the_weights() {
        let shop = ShopSettings {
            curse_backfire_base: 0.0,
            curse_backfire_max: 0.0,
            ..ShopSettings::default()
        };
        let common = curse("common", 20, "any_team", true);
        let rare = curse("rare", 90, "any_team", true);
        let deck = [
            DeckEntry {
                key: 0,
                card: &common,
                copies_left: 1,
                can_hit_buyer: true,
            },
            DeckEntry {
                key: 1,
                card: &rare,
                copies_left: 1,
                can_hit_buyer: true,
            },
        ];
        let mut rng = StdRng::seed_from_u64(11);
        let mut rare_share = |spend| {
            let draws = 4_000;
            let rare = (0..draws)
                .filter(|_| {
                    shop.draw_curse(spend, TeamRole::Hunter, &deck, &mut rng)
                        == Ok(CurseDraw::Curse(1))
                })
                .count();
            rare as f64 / draws as f64
        };
        let expected = |spend| {
            let (c, r) = (shop.weight(20, 1, spend), shop.weight(90, 1, spend));
            r / (c + r)
        };
        for spend in [50, 150, 400] {
            assert!(
                (rare_share(spend) - expected(spend)).abs() < 0.03,
                "{spend}"
            );
        }
    }

    #[test]
    fn a_far_off_curse_is_still_drawn_when_it_is_all_that_is_left() {
        // exp(-3200) underflows to zero; log weights keep it drawable.
        let shop = ShopSettings {
            curse_rarity_sigma: 1.0,
            ..ShopSettings::default()
        };
        assert_eq!(shop.weight(100, 1, 50), 0.0);
        let rare = curse("rare", 100, "any_team", true);
        let deck = [DeckEntry {
            key: "rare",
            card: &rare,
            copies_left: 1,
            can_hit_buyer: true,
        }];
        let mut rng = StdRng::seed_from_u64(1);
        for _ in 0..50 {
            assert!(shop
                .draw_curse(50, TeamRole::Hunter, &deck, &mut rng)
                .is_ok());
        }
        let always = ShopSettings {
            curse_backfire_base: 1.0,
            curse_backfire_max: 1.0,
            ..shop
        };
        assert_eq!(
            always.draw_curse(50, TeamRole::Hunter, &deck, &mut rng),
            Ok(CurseDraw::Backfire("rare"))
        );
    }

    #[test]
    fn the_preview_reflects_what_is_left_and_who_it_can_hit() {
        let shop = ShopSettings::default();
        let common = curse("common", 20, "hunted", true);
        let deck = [DeckEntry {
            key: 0,
            card: &common,
            copies_left: 2,
            can_hit_buyer: true,
        }];
        // Only commons left: spending more can't promise a rare curse.
        let rich = shop.preview(5_000, TeamRole::Hunted, &deck).unwrap();
        assert_eq!(rich.rarity, RarityBand::Common);
        assert_eq!(rich.risk, RiskBand::VeryHigh);
        // A Hunter can't be hit by a Hunted-only curse, so there's no risk.
        assert_eq!(
            shop.preview(5_000, TeamRole::Hunter, &deck).unwrap().risk,
            RiskBand::None
        );
        let empty = [DeckEntry {
            copies_left: 0,
            ..deck[0]
        }];
        assert_eq!(shop.preview(50, TeamRole::Hunted, &empty), None);
    }

    #[test]
    fn settings_validation_refuses_broken_numbers() {
        assert_eq!(ShopSettings::default().validate(), Ok(()));
        let broken = [
            ShopSettings {
                curse_rarity_sigma: 0.0,
                ..ShopSettings::default()
            },
            ShopSettings {
                curse_rarity_sigma: f64::NAN,
                ..ShopSettings::default()
            },
            ShopSettings {
                curse_spend_scale: 0,
                ..ShopSettings::default()
            },
            ShopSettings {
                curse_backfire_base: 0.8,
                ..ShopSettings::default()
            },
            ShopSettings {
                curse_backfire_max: 1.5,
                ..ShopSettings::default()
            },
            ShopSettings {
                curse_rarity_floor: 0.0,
                ..ShopSettings::default()
            },
            ShopSettings {
                min_curse_cost: -1,
                ..ShopSettings::default()
            },
        ];
        for settings in broken {
            assert!(settings.validate().is_err(), "{settings:?}");
        }
    }
}
