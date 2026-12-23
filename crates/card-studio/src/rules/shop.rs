//! The Risky Curse Shop (`docs/CARD_PACKS.md` §6). A game sets what each spend
//! is worth: the rarity a draw centres on, and the chance it backfires.
use rand::Rng;
use serde::{Deserialize, Serialize};

use crate::schema::{CardDef, CardKind, TeamRole};

/// The most steps a game's odds can have.
pub const MAX_CURSE_STEPS: usize = 10;

/// What one spend is worth in the Curse Shop.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct CurseStep {
    pub spend: i64,
    /// The rarity a draw centres on, from 1 to 100.
    pub rarity: f64,
    /// The chance the purchase backfires, from 0 to 1.
    pub backfire: f64,
}

/// A game's Curse Shop numbers, fixed once the game starts.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ShopSettings {
    /// Cheapest first; the first is the minimum spend. Between two steps the
    /// odds move in a straight line, and after the last they stay put.
    pub curse_steps: Vec<CurseStep>,
    /// How far from its centre a draw strays.
    pub curse_rarity_sigma: f64,
}

impl Default for ShopSettings {
    /// The more a team pays, the rarer the curse and the safer the draw.
    fn default() -> Self {
        let step = |spend, rarity, backfire| CurseStep {
            spend,
            rarity,
            backfire,
        };
        Self {
            curse_steps: vec![
                step(50, 20.0, 0.40),
                step(100, 50.0, 0.25),
                step(200, 80.0, 0.10),
                step(350, 95.0, 0.05),
            ],
            curse_rarity_sigma: 22.0,
        }
    }
}

impl ShopSettings {
    /// The least a curse can cost.
    pub fn min_spend(&self) -> i64 {
        self.curse_steps.first().map_or(0, |s| s.spend)
    }

    /// The most a curse can cost: paying more would change nothing.
    pub fn max_spend(&self) -> i64 {
        self.curse_steps.last().map_or(0, |s| s.spend)
    }

    /// What `spend` is worth. Below the minimum it reads like the minimum.
    fn at(&self, spend: i64) -> CurseStep {
        let steps = &self.curse_steps;
        let next = steps.partition_point(|s| s.spend <= spend);
        let last = next.checked_sub(1).map(|i| steps[i]);
        match (last, steps.get(next).copied()) {
            (Some(a), Some(b)) => {
                let along = (spend - a.spend) as f64 / (b.spend - a.spend) as f64;
                let between = |a: f64, b: f64| a + (b - a) * along;
                CurseStep {
                    spend,
                    rarity: between(a.rarity, b.rarity),
                    backfire: between(a.backfire, b.backfire),
                }
            }
            (Some(step), None) | (None, Some(step)) => step,
            // `validate` refuses a shop with no steps.
            (None, None) => CurseStep {
                spend,
                rarity: 1.0,
                backfire: 0.0,
            },
        }
    }

    /// The rarity a draw at `spend` centres on.
    pub fn rarity_centre(&self, spend: i64) -> f64 {
        self.at(spend).rarity
    }

    /// Probability that a purchase at `spend` backfires on the buyer.
    pub fn backfire_chance(&self, spend: i64) -> f64 {
        self.at(spend).backfire.clamp(0.0, 1.0)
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
    pub fn risk_free(&self) -> Self {
        let mut shop = self.clone();
        for step in &mut shop.curse_steps {
            step.backfire = 0.0;
        }
        shop
    }

    /// The bands for `spend` alone, before the deck is known. Use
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
        if spend < self.min_spend() {
            return Err(ShopError::BelowMinimum(self.min_spend()));
        }
        if spend > self.max_spend() {
            return Err(ShopError::AboveMaximum(self.max_spend()));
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
        let steps = &self.curse_steps;
        let sigma = self.curse_rarity_sigma;
        let problem = if steps.is_empty() {
            "The Curse Shop needs at least one step".into()
        } else if steps.len() > MAX_CURSE_STEPS {
            format!("The Curse Shop can have at most {MAX_CURSE_STEPS} steps")
        } else if steps[0].spend < 0 {
            "A curse can't cost less than $0".into()
        } else if steps.windows(2).any(|s| s[0].spend >= s[1].spend) {
            "Each Curse Shop step needs a different spend, cheapest first".into()
        } else if steps.iter().any(|s| !(1.0..=100.0).contains(&s.rarity)) {
            "Curse rarities must be between 1 and 100".into()
        } else if steps.iter().any(|s| !(0.0..=1.0).contains(&s.backfire)) {
            "Backfire chances must be between 0% and 100%".into()
        } else if !(sigma.is_finite() && sigma > 0.0) {
            "The rarity spread must be above zero".into()
        } else {
            return Ok(());
        };
        Err(problem)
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
    AboveMaximum(i64),
    OutOfStock,
}

impl std::fmt::Display for ShopError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::BelowMinimum(min) => write!(f, "The minimum spend is ${min}."),
            Self::AboveMaximum(max) => write!(f, "The most you can spend is ${max}."),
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

    /// A shop with the given `(spend, rarity, backfire)` steps.
    fn shop(steps: &[(i64, f64, f64)]) -> ShopSettings {
        ShopSettings {
            curse_steps: steps
                .iter()
                .map(|&(spend, rarity, backfire)| CurseStep {
                    spend,
                    rarity,
                    backfire,
                })
                .collect(),
            ..ShopSettings::default()
        }
    }

    #[test]
    fn odds_run_straight_between_the_steps_and_stop_at_the_ends() {
        let shop = shop(&[(50, 20.0, 0.4), (100, 60.0, 0.2), (300, 90.0, 0.6)]);
        let at = |spend| (shop.rarity_centre(spend), shop.backfire_chance(spend));
        let near = |(r, b): (f64, f64), (x, y): (f64, f64)| {
            assert!((r - x).abs() < 1e-9 && (b - y).abs() < 1e-9, "{r} {b}");
        };
        near(at(50), (20.0, 0.4));
        near(at(75), (40.0, 0.3));
        near(at(100), (60.0, 0.2));
        // The risk can turn round part of the way up.
        near(at(200), (75.0, 0.4));
        near(at(300), (90.0, 0.6));
        near(at(1_000_000), (90.0, 0.6));
        // Spending below the minimum previews like the minimum.
        near(at(0), (20.0, 0.4));
        assert_eq!((shop.min_spend(), shop.max_spend()), (50, 300));
    }

    #[test]
    fn by_default_paying_more_is_rarer_and_safer() {
        let shop = ShopSettings::default();
        assert_eq!(
            shop.odds(50),
            CurseOdds {
                rarity: RarityBand::Common,
                risk: RiskBand::High
            }
        );
        assert_eq!(
            shop.odds(shop.max_spend()),
            CurseOdds {
                rarity: RarityBand::VeryRare,
                risk: RiskBand::Low
            }
        );
        for spend in shop.min_spend()..shop.max_spend() {
            assert!(shop.rarity_centre(spend + 1) > shop.rarity_centre(spend));
            assert!(shop.backfire_chance(spend + 1) < shop.backfire_chance(spend));
        }
    }

    #[test]
    fn a_single_step_is_a_fixed_price() {
        let shop = shop(&[(80, 45.0, 0.25)]);
        assert_eq!(shop.validate(), Ok(()));
        assert_eq!((shop.min_spend(), shop.max_spend()), (80, 80));
        assert_eq!(shop.odds(80), shop.odds(500));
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
        assert_eq!(
            shop.draw_curse(351, TeamRole::Hunter, &deck, &mut rng),
            Err(ShopError::AboveMaximum(350))
        );
        // A certain backfire on a Hunter can only be Lethargy.
        let always = self::shop(&[(50, 20.0, 1.0)]);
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
        let shop = ShopSettings::default().risk_free();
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
        for spend in [50, 150, 350] {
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
            curse_steps: self::shop(&[(50, 20.0, 1.0)]).curse_steps,
            ..shop
        };
        assert_eq!(
            always.draw_curse(50, TeamRole::Hunter, &deck, &mut rng),
            Ok(CurseDraw::Backfire("rare"))
        );
    }

    #[test]
    fn the_preview_reflects_what_is_left_and_who_it_can_hit() {
        let shop = shop(&[(50, 20.0, 0.1), (350, 95.0, 0.7)]);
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
        let spread = |curse_rarity_sigma| ShopSettings {
            curse_rarity_sigma,
            ..ShopSettings::default()
        };
        let broken = [
            spread(0.0),
            spread(f64::NAN),
            shop(&[]),
            shop(&[(50, 20.0, 0.1); MAX_CURSE_STEPS + 1]),
            shop(&[(50, 20.0, 0.1), (50, 30.0, 0.1)]),
            shop(&[(100, 20.0, 0.1), (50, 30.0, 0.1)]),
            shop(&[(-1, 20.0, 0.1)]),
            shop(&[(50, 0.0, 0.1)]),
            shop(&[(50, f64::NAN, 0.1)]),
            shop(&[(50, 20.0, 1.5)]),
            shop(&[(50, 20.0, -0.1)]),
        ];
        for settings in broken {
            assert!(settings.validate().is_err(), "{settings:?}");
        }
    }
}
