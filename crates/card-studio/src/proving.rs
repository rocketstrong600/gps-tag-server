//! What a card asks a team to prove, in the words the proof part reads.
use std::collections::BTreeMap;

use flow::gps::Position;
use proof::{
    model::Subject,
    spec::{Choice, ChoiceOption, Near, Place, Spec},
};

use crate::{
    card_table::InstanceId,
    card_type::{CardKind, CardType},
    card_view::interpolate_vars,
    role::held_thing,
    schema::{CardDef, GpsRuleSpec, VerifySpec},
};

/// The name cards ask for proof by.
pub const CARD: &str = "card";

/// What proof of a card's step is for. `checkpoint` is `"default"` for a card
/// with a single verify step.
pub fn card_step(instance: InstanceId, checkpoint: &str) -> Subject {
    Subject { asked_by: CARD.into(), id: instance, step: checkpoint.into() }
}

impl CardDef {
    /// What step `id` asks for, with `vars` filled in, if the card has such a
    /// step.
    pub fn asks(&self, id: &str, vars: &BTreeMap<String, String>) -> Option<Spec> {
        let verify = self.verify_step(id)?;
        Some(Spec { task: self.task(id, vars), ..verify.asks(vars) })
    }

    /// The card as the team was given it.
    fn task(&self, id: &str, vars: &BTreeMap<String, String>) -> String {
        let fill = |s: &str| interpolate_vars(s, vars);
        let body = fill(&self.body);
        // Whatever asks for the evidence, it's a card to prove to the team.
        let asked = CardKind::first_or_any(CardType::is_proved).one();
        let mut task = format!("The team's {asked}: {}", fill(&self.title));
        if !body.trim().is_empty() {
            task.push_str(&format!("\n{body}"));
        }
        if let Some(step) = self.checkpoints.iter().find(|c| c.id == id) {
            task.push_str(&format!("\nThis step: {}", fill(&step.label)));
        }
        task
    }
}

impl VerifySpec {
    fn asks(&self, vars: &BTreeMap<String, String>) -> Spec {
        let fill = |s: &str| interpolate_vars(s, vars);
        let filled = |s: &Option<String>| s.as_deref().map(fill);
        Spec {
            noun: "card".into(),
            capture: self.capture,
            camera_facing: self.camera_facing,
            audio: self.audio.unwrap_or(false),
            min_secs: self.min_secs,
            max_secs: self.max_secs,
            label_prompt: filled(&self.label_prompt),
            require_gps: self.require_gps,
            near: self.gps_rule.as_ref().map(|rule| rule.near(vars)),
            reviewer: self.reviewer,
            task: String::new(),
            context: filled(&self.context),
            anti_spoof: self.anti_spoof,
            pass_confidence: self.pass_confidence,
            fail_confidence: self.fail_confidence,
            min_checks_pass: self.min_checks_pass,
            checks: self
                .checks
                .iter()
                .map(|check| proof::spec::Check {
                    question: fill(&check.question),
                    yes_means: filled(&check.yes_means),
                    no_means: filled(&check.no_means),
                    ..check.clone()
                })
                .collect(),
            choice: self.choice.as_ref().map(|choice| Choice {
                prompt: fill(&choice.prompt),
                options: choice
                    .options
                    .iter()
                    .map(|option| ChoiceOption {
                        id: option.id.clone(),
                        label: fill(&option.label),
                        criteria: fill(&option.criteria),
                        reject: option.reject,
                    })
                    .collect(),
                min_confidence: choice.min_confidence,
            }),
            allow_appeal: self.allow_appeal,
            gm_notes: filled(&self.gm_notes),
        }
    }
}

impl GpsRuleSpec {
    fn near(&self, vars: &BTreeMap<String, String>) -> Near {
        let (place, radius_m) = match self {
            Self::Point { lat, lon, radius_m } => {
                (Place::At(Position { lat: *lat, lon: *lon, accuracy_m: 0.0 }), radius_m)
            }
            Self::ChosenPoint { input, radius_m } => {
                let chosen = vars.get(input).and_then(|s| Position::parse_lat_lon(s));
                (chosen.map_or(Place::Unrecorded, Place::At), radius_m)
            }
            Self::Relative { radius_m, .. } => (Place::Moving(held_thing().into()), radius_m),
        };
        Near { place, radius_m: *radius_m }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::{
        CheckpointDef, VerifyCheckSpec, VerifyChoiceOption, VerifyChoiceSpec, SINGLE_STEP_CHECKPOINT,
    };

    fn challenge(title: &str, body: &str) -> CardDef {
        let card = serde_json::json!({
            "id": "c", "kind": "challenge", "template": "t", "title": title, "body": body,
        });
        serde_json::from_value(card).unwrap()
    }

    fn vars(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    fn verify() -> VerifySpec {
        VerifySpec {
            label_prompt: Some("Which {{item}}?".into()),
            context: Some("In {{city}}.".into()),
            checks: vec![VerifyCheckSpec {
                id: "item".into(),
                question: "Is a real {{item}} visible?".into(),
                yes_means: Some("A real {{item}}.".into()),
                no_means: Some("No {{item}}.".into()),
                required: true,
                pass_confidence: None,
                fail_confidence: None,
            }],
            choice: Some(VerifyChoiceSpec {
                prompt: "Which {{item}} is it?".into(),
                options: vec![VerifyChoiceOption {
                    id: "old".into(),
                    label: "Old {{item}}".into(),
                    criteria: "A {{item}} from before 1950.".into(),
                    reject: true,
                    on_choose: Vec::new(),
                }],
                min_confidence: Some(0.8),
            }),
            gm_notes: Some("Any {{item}} will do.".into()),
            ..VerifySpec::default()
        }
    }

    #[test]
    fn what_a_card_asks_has_its_words_filled_in() {
        let card = CardDef { verify: Some(verify()), ..challenge("Find a {{item}}", "Somewhere in {{city}}.") };
        let asked = card.asks(SINGLE_STEP_CHECKPOINT, &vars(&[("item", "postbox"), ("city", "Cairns")])).unwrap();
        assert_eq!(asked.task, "The team's challenge: Find a postbox\nSomewhere in Cairns.");
        assert_eq!(asked.label_prompt.as_deref(), Some("Which postbox?"));
        assert_eq!(asked.context.as_deref(), Some("In Cairns."));
        assert_eq!(asked.gm_notes.as_deref(), Some("Any postbox will do."));
        let check = &asked.checks[0];
        assert_eq!(check.question, "Is a real postbox visible?");
        assert_eq!(check.yes_means.as_deref(), Some("A real postbox."));
        assert_eq!(check.no_means.as_deref(), Some("No postbox."));
        let choice = asked.choice.unwrap();
        assert_eq!((choice.prompt.as_str(), choice.min_confidence), ("Which postbox is it?", Some(0.8)));
        assert_eq!(
            choice.options,
            [ChoiceOption {
                id: "old".into(),
                label: "Old postbox".into(),
                criteria: "A postbox from before 1950.".into(),
                reject: true,
            }]
        );
        assert_eq!(card.asks("pier", &BTreeMap::new()), None);
    }

    #[test]
    fn a_step_is_part_of_its_cards_task() {
        let card = CardDef {
            checkpoints: vec![CheckpointDef {
                id: "pier".into(),
                label: "The {{which}} pier".into(),
                reward_cash: None,
                verify: VerifySpec::default(),
            }],
            ..challenge("Two piers", " ")
        };
        let asked = card.asks("pier", &vars(&[("which", "north")])).unwrap();
        assert_eq!(asked.task, "The team's challenge: Two piers\nThis step: The north pier");
    }

    #[test]
    fn a_chosen_spot_that_was_never_recorded_is_still_wanted() {
        let rule = GpsRuleSpec::ChosenPoint { input: "spot".into(), radius_m: 40.0 };
        let near = |vars| rule.near(&vars);
        let chosen = Position { lat: -16.92, lon: 145.77, accuracy_m: 0.0 };
        assert_eq!(near(vars(&[("spot", "-16.92,145.77")])), Near { place: Place::At(chosen), radius_m: 40.0 });
        assert_eq!(near(vars(&[])).place, Place::Unrecorded);
    }
}
