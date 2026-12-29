//! What a team earns for an approved checkpoint or a completed card. Rewards add
//! up: a checkpoint's `reward_cash` when that stop is approved, then `economy`,
//! the chosen option's `on_choose` and `on_complete` when the card is complete.
use crate::{
    card_type::CardType,
    schema::{CardActionSpec, CardDef, CardKind, Recipient, VerifySpec},
};
use serde::{Deserialize, Serialize};

/// One payment, ready for the ledger and the deck.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Payout {
    pub cash: i64,
    pub time_secs: i64,
    pub grants: Vec<CardGrant>,
    /// Actions this milestone doesn't run yet: calls, texts, custom handlers and
    /// anything paid to another team. The server shows them to the Gamemaster.
    pub deferred: Vec<CardActionSpec>,
}

/// Cards the completing team receives, even past its hand limit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CardGrant {
    Draw {
        deck: CardKind,
        count: u16,
    },
    /// One bought unseen, for nothing.
    Mystery {
        deck: CardKind,
        risk_free: bool,
        rarity_min: Option<u8>,
        rarity_max: Option<u8>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PayoutError {
    UnknownCheckpoint(String),
    /// The card asks which option applies, and none was given.
    ChoiceRequired,
    UnknownOption(String),
    /// That option rejects the submission, so nothing is complete.
    RejectingOption(String),
}

impl std::fmt::Display for PayoutError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnknownCheckpoint(id) => write!(f, "This card has no checkpoint '{id}'."),
            Self::ChoiceRequired => f.write_str("Choose which option the team completed."),
            Self::UnknownOption(id) => write!(f, "This card has no option '{id}'."),
            Self::RejectingOption(id) => {
                write!(
                    f,
                    "Option '{id}' rejects the submission instead of completing it."
                )
            }
        }
    }
}

impl std::error::Error for PayoutError {}

impl Payout {
    /// What a list of actions pays the team that runs it.
    pub fn from_actions(actions: &[CardActionSpec]) -> Self {
        let mut payout = Self::default();
        payout.add(actions);
        payout
    }

    fn add(&mut self, actions: &[CardActionSpec]) {
        for action in actions {
            let to_self = matches!(action.recipient(), None | Some(Recipient::SelfTeam));
            let mystery = CardKind::first(CardType::is_mystery);
            match *action {
                CardActionSpec::AddCash { delta, .. } if to_self => self.cash += delta,
                CardActionSpec::AddTimeSecs { delta, .. } if to_self => self.time_secs += delta,
                CardActionSpec::DrawCards { deck, count } => {
                    self.grants.push(CardGrant::Draw { deck, count })
                }
                CardActionSpec::GrantCurseCard {
                    risk_free,
                    rarity_min,
                    rarity_max,
                } if mystery.is_some() => self.grants.extend(mystery.map(|deck| CardGrant::Mystery {
                    deck,
                    risk_free,
                    rarity_min,
                    rarity_max,
                })),
                _ => self.deferred.push(action.clone()),
            }
        }
    }
}

impl Payout {
    /// Add the chosen option's `on_choose`. A verification that asks a choice
    /// needs a non-rejecting option; one that doesn't must not be given one.
    fn choose(
        &mut self,
        verify: Option<&VerifySpec>,
        option: Option<&str>,
    ) -> Result<(), PayoutError> {
        match (verify.and_then(|v| v.choice.as_ref()), option) {
            (None, None) => Ok(()),
            (Some(_), None) => Err(PayoutError::ChoiceRequired),
            (None, Some(id)) => Err(PayoutError::UnknownOption(id.into())),
            (Some(choice), Some(id)) => {
                let chosen = choice
                    .options
                    .iter()
                    .find(|o| o.id == id)
                    .ok_or_else(|| PayoutError::UnknownOption(id.into()))?;
                if chosen.reject {
                    return Err(PayoutError::RejectingOption(id.into()));
                }
                self.add(&chosen.on_choose);
                Ok(())
            }
        }
    }
}

impl CardDef {
    /// The reward for approving one checkpoint, paid as soon as that stop is
    /// approved. `option` is the checkpoint's own choice option, if it asks one.
    pub fn checkpoint_payout(
        &self,
        checkpoint: &str,
        option: Option<&str>,
    ) -> Result<Payout, PayoutError> {
        let stop = self
            .checkpoints
            .iter()
            .find(|c| c.id == checkpoint)
            .ok_or_else(|| PayoutError::UnknownCheckpoint(checkpoint.into()))?;
        let mut payout = Payout {
            cash: stop.reward_cash.unwrap_or(0),
            ..Payout::default()
        };
        payout.choose(Some(&stop.verify), option)?;
        Ok(payout)
    }

    /// The reward for completing the card, on top of its checkpoint rewards.
    /// `option` is the card-level `[cards.verify.choice]` option, if it asks one.
    pub fn completion_payout(&self, option: Option<&str>) -> Result<Payout, PayoutError> {
        let economy = self.economy.clone().unwrap_or_default();
        let mut payout = Payout {
            cash: economy.reward_cash,
            time_secs: economy.reward_time_secs,
            ..Payout::default()
        };
        payout.choose(self.verify.as_ref(), option)?;
        payout.add(&self.on_complete);
        Ok(payout)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::card_type::tests::kind;
    use crate::rules::test_card;
    use serde_json::json;

    fn city_triangle() -> CardDef {
        test_card(json!({
            "economy": { "reward_cash": 100 },
            "checkpoints": [
                { "id": "clock", "label": "Clock", "reward_cash": 10, "verify": { "capture": "photo" } },
                { "id": "bridge", "label": "Bridge", "verify": { "capture": "video" } },
            ],
            "on_complete": [
                { "type": "add_cash", "delta": 15 },
                { "type": "add_time_secs", "delta": 120 },
                { "type": "add_cash", "to": "hunted", "delta": -20 },
                { "type": "draw_cards", "deck": "challenge", "count": 2 },
                { "type": "grant_curse_card", "rarity_max": 40 },
                { "type": "send_sms", "body": "Nice work" },
            ],
        }))
    }

    #[test]
    fn rewards_add_up_and_unsupported_actions_wait() {
        let card = city_triangle();
        assert_eq!(card.checkpoint_payout("clock", None).unwrap().cash, 10);
        assert_eq!(
            card.checkpoint_payout("bridge", None).unwrap(),
            Payout::default()
        );
        assert_eq!(
            card.checkpoint_payout("nope", None),
            Err(PayoutError::UnknownCheckpoint("nope".into()))
        );
        let done = card.completion_payout(None).unwrap();
        assert_eq!((done.cash, done.time_secs), (115, 120));
        assert_eq!(
            done.grants,
            [
                CardGrant::Draw {
                    deck: kind("challenge"),
                    count: 2
                },
                CardGrant::Mystery {
                    deck: kind("curse"),
                    risk_free: true,
                    rarity_min: None,
                    rarity_max: Some(40)
                },
            ]
        );
        assert_eq!(
            done.deferred.len(),
            2,
            "the caller handles the Hunted's fine and the text"
        );
        // The badge promises exactly what the checkpoints and completion pay.
        assert_eq!(card.derived_badge().as_deref(), Some("$125"));
        assert_eq!(done.cash + 10, 125);
    }

    #[test]
    fn choices_pick_the_option_that_applies() {
        let card = test_card(json!({
            "economy": { "reward_cash": 20 },
            "verify": {
                "capture": "photo",
                "choice": {
                    "prompt": "How did they cross?",
                    "options": [
                        { "id": "ferry", "label": "Ferry", "criteria": "", "on_choose": [{ "type": "add_cash", "delta": 80 }] },
                        { "id": "walk", "label": "Walk", "criteria": "", "on_choose": [{ "type": "add_cash", "delta": 20 }] },
                        { "id": "none", "label": "Neither", "criteria": "", "reject": true },
                    ],
                },
            },
        }));
        assert_eq!(card.completion_payout(Some("ferry")).unwrap().cash, 100);
        assert_eq!(card.completion_payout(Some("walk")).unwrap().cash, 40);
        assert_eq!(card.derived_badge().as_deref(), Some("$40–$100"));
        assert_eq!(
            card.completion_payout(None),
            Err(PayoutError::ChoiceRequired)
        );
        assert_eq!(
            card.completion_payout(Some("none")),
            Err(PayoutError::RejectingOption("none".into()))
        );
        assert_eq!(
            card.completion_payout(Some("bus")),
            Err(PayoutError::UnknownOption("bus".into()))
        );
        let plain = test_card(json!({ "economy": { "reward_cash": 5 } }));
        assert_eq!(
            plain.completion_payout(Some("ferry")),
            Err(PayoutError::UnknownOption("ferry".into()))
        );
    }

    #[test]
    fn checkpoint_choices_pay_with_their_stop_and_show_on_the_badge() {
        let card = test_card(json!({
            "economy": { "reward_cash": 30 },
            "checkpoints": [
                { "id": "start", "label": "Start", "reward_cash": 10, "verify": { "capture": "photo" } },
                { "id": "cross", "label": "Cross", "verify": {
                    "capture": "video",
                    "choice": { "prompt": "How?", "options": [
                        { "id": "ferry", "label": "Ferry", "criteria": "", "on_choose": [{ "type": "add_cash", "delta": 50 }] },
                        { "id": "walk", "label": "Walk", "criteria": "" },
                        { "id": "none", "label": "Neither", "criteria": "", "reject": true },
                    ]},
                }},
            ],
        }));
        assert_eq!(
            card.checkpoint_payout("cross", Some("ferry")).unwrap().cash,
            50
        );
        assert_eq!(
            card.checkpoint_payout("cross", Some("walk")).unwrap().cash,
            0
        );
        assert_eq!(
            card.checkpoint_payout("cross", None),
            Err(PayoutError::ChoiceRequired)
        );
        assert_eq!(
            card.checkpoint_payout("cross", Some("none")),
            Err(PayoutError::RejectingOption("none".into()))
        );
        assert_eq!(
            card.checkpoint_payout("start", Some("ferry")),
            Err(PayoutError::UnknownOption("ferry".into()))
        );
        assert_eq!(card.completion_payout(None).unwrap().cash, 30);
        assert_eq!(card.derived_badge().as_deref(), Some("$40–$90"));
    }

    #[test]
    fn time_only_choices_show_a_range_of_minutes() {
        let card = test_card(json!({
            "economy": { "reward_time_secs": 60 },
            "verify": { "capture": "photo", "choice": { "prompt": "Which?", "options": [
                { "id": "short", "label": "Short", "criteria": "" },
                { "id": "long", "label": "Long", "criteria": "", "on_choose": [{ "type": "add_time_secs", "delta": 120 }] },
            ]}},
        }));
        assert_eq!(card.derived_badge().as_deref(), Some("+1–3 min"));
        assert_eq!(card.completion_payout(Some("long")).unwrap().time_secs, 180);
    }
}
