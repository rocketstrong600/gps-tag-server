//! Maps `[cards.verify]` onto the Gemini Decisions API and judges its answers.
//!
//! The Decisions API answers independent typed questions about one shared input
//! (the evidence plus optional text context) and returns calibrated probabilities.
//! It applies no thresholds and never combines answers, so this module does both:
//! [`questions`] builds the request's `questions` map from a verify spec, and
//! [`evaluate`] turns the returned answers into an approve / reject / review verdict.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{
    card_view::interpolate_vars,
    schema::{CaptureMode, VerifyCheckSpec, VerifySpec},
};

/// Question key of the built-in live-capture (anti-spoof) check.
pub const LIVE_CAPTURE_CHECK_ID: &str = "live-capture";
/// Question key of the card's choice question.
pub const CHOICE_QUESTION_KEY: &str = "choice";

/// How sure the model must be that the answer is yes before a check passes.
pub const DEFAULT_PASS_CONFIDENCE: f32 = 0.85;
/// How sure the model must be that the answer is no before a check fails.
pub const DEFAULT_FAIL_CONFIDENCE: f32 = 0.90;
/// Probability the chosen option must reach before a choice is applied automatically.
pub const DEFAULT_CHOICE_MIN_CONFIDENCE: f32 = 0.70;

/// One entry of a Decisions API request's `questions` map.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DecisionQuestion {
    Noul {
        instructions: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        criteria: Option<NoulCriteria>,
    },
    Choice {
        instructions: String,
        criteria: BTreeMap<String, String>,
    },
}

/// What yes and no mean for a `noul` question.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct NoulCriteria {
    pub true_description: String,
    pub false_description: String,
}

/// One entry of a Decisions API response's `answers` map.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DecisionAnswer {
    /// `noul` is the calibrated probability that the answer is yes.
    Noul { noul: f32, confidence: f32 },
    Choice {
        choice: String,
        probabilities: BTreeMap<String, f32>,
        confidence: f32,
    },
}

/// Whether the model's answer to one check is confident enough either way.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckOutcome {
    Pass,
    Fail,
    Unsure,
}

/// One check's answer alongside the limits it was judged against (for the GM queue).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CheckResult {
    pub id: String,
    pub required: bool,
    /// Probability of yes, or `None` when the answer was missing.
    pub p_yes: Option<f32>,
    pub pass_confidence: f32,
    pub fail_confidence: f32,
    pub outcome: CheckOutcome,
}

/// The chosen option of a choice question and whether it cleared `min_confidence`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ChoiceResult {
    pub option: String,
    pub confidence: f32,
    pub min_confidence: f32,
    pub confident: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "verdict", rename_all = "snake_case")]
pub enum Verdict {
    /// Approved; `option` is the choice option whose `on_choose` actions run.
    Approve { option: Option<String> },
    /// Rejected by a confident failed check, or by a confident `reject = true` option.
    Reject { option: Option<String> },
    /// Not confident enough either way: send to the Gamemaster.
    Review,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Evaluation {
    pub verdict: Verdict,
    pub checks: Vec<CheckResult>,
    pub choice: Option<ChoiceResult>,
}

/// The built-in check asked when `anti_spoof` is on, for photo and video capture.
pub fn live_capture_check(capture: CaptureMode) -> Option<VerifyCheckSpec> {
    let (medium, copy) = match capture {
        CaptureMode::Photo => ("photo", "another photo"),
        CaptureMode::Video => ("video", "another recording"),
        _ => return None,
    };
    let taken = if capture == CaptureMode::Photo { "taken" } else { "recorded" };
    Some(VerifyCheckSpec {
        id: LIVE_CAPTURE_CHECK_ID.to_string(),
        question: format!("Was this {medium} {taken} directly of a real, physical scene?"),
        yes_means: Some("The camera was pointed at the real scene itself.".to_string()),
        no_means: Some(format!(
            "It shows a screen, monitor, printout, poster or {copy} of the scene, \
             or the frame is covered, blank or too blurred to make out."
        )),
        required: true,
        pass_confidence: None,
        fail_confidence: None,
    })
}

/// Every yes/no check the Decision Model answers: the live-capture check (when it
/// applies) followed by the card's own checks.
pub fn decision_checks(v: &VerifySpec) -> Vec<VerifyCheckSpec> {
    let live = v.anti_spoof.then(|| live_capture_check(v.capture)).flatten();
    live.into_iter().chain(v.checks.iter().cloned()).collect()
}

pub fn pass_confidence(v: &VerifySpec, check: &VerifyCheckSpec) -> f32 {
    check
        .pass_confidence
        .or(v.pass_confidence)
        .unwrap_or(DEFAULT_PASS_CONFIDENCE)
}

pub fn fail_confidence(v: &VerifySpec, check: &VerifyCheckSpec) -> f32 {
    check
        .fail_confidence
        .or(v.fail_confidence)
        .unwrap_or(DEFAULT_FAIL_CONFIDENCE)
}

/// Optional text sent with the evidence as part of the shared input.
pub fn context(v: &VerifySpec, vars: &BTreeMap<String, String>) -> Option<String> {
    v.context
        .as_deref()
        .map(str::trim)
        .filter(|c| !c.is_empty())
        .map(|c| interpolate_vars(c, vars))
}

/// The request's `questions` map for an AI-reviewed verify spec.
pub fn questions(
    v: &VerifySpec,
    vars: &BTreeMap<String, String>,
) -> BTreeMap<String, DecisionQuestion> {
    let fill = |s: &str| interpolate_vars(s, vars);
    let mut out: BTreeMap<String, DecisionQuestion> = decision_checks(v)
        .into_iter()
        .map(|c| {
            let criteria = c.yes_means.zip(c.no_means).map(|(yes, no)| NoulCriteria {
                true_description: fill(&yes),
                false_description: fill(&no),
            });
            let q = DecisionQuestion::Noul {
                instructions: fill(&c.question),
                criteria,
            };
            (c.id, q)
        })
        .collect();
    if let Some(choice) = &v.choice {
        out.insert(
            CHOICE_QUESTION_KEY.to_string(),
            DecisionQuestion::Choice {
                instructions: fill(&choice.prompt),
                criteria: choice
                    .options
                    .iter()
                    .map(|o| (o.id.clone(), fill(&o.criteria)))
                    .collect(),
            },
        );
    }
    out
}

/// Judge one check: pass when sure enough of yes, fail when sure enough of no.
pub fn check_outcome(p_yes: f32, pass_confidence: f32, fail_confidence: f32) -> CheckOutcome {
    if p_yes >= pass_confidence {
        CheckOutcome::Pass
    } else if 1.0 - p_yes >= fail_confidence {
        CheckOutcome::Fail
    } else {
        CheckOutcome::Unsure
    }
}

/// Combine the answers into a verdict. Missing or mistyped answers count as unsure,
/// so API errors and partial responses always reach the Gamemaster.
pub fn evaluate(v: &VerifySpec, answers: &BTreeMap<String, DecisionAnswer>) -> Evaluation {
    let checks: Vec<CheckResult> = decision_checks(v)
        .iter()
        .map(|c| {
            let p_yes = match answers.get(&c.id) {
                Some(DecisionAnswer::Noul { noul, .. }) => Some(*noul),
                _ => None,
            };
            let (pass, fail) = (pass_confidence(v, c), fail_confidence(v, c));
            CheckResult {
                id: c.id.clone(),
                required: c.required,
                p_yes,
                pass_confidence: pass,
                fail_confidence: fail,
                outcome: p_yes.map_or(CheckOutcome::Unsure, |p| check_outcome(p, pass, fail)),
            }
        })
        .collect();

    let choice = v.choice.as_ref().and_then(|spec| {
        let Some(DecisionAnswer::Choice { choice, confidence, .. }) =
            answers.get(CHOICE_QUESTION_KEY)
        else {
            return None;
        };
        let min = spec.min_confidence.unwrap_or(DEFAULT_CHOICE_MIN_CONFIDENCE);
        Some(ChoiceResult {
            option: choice.clone(),
            confidence: *confidence,
            min_confidence: min,
            confident: *confidence >= min,
        })
    });

    let verdict = match checks_outcome(v, &checks) {
        CheckOutcome::Fail => Verdict::Reject { option: None },
        CheckOutcome::Unsure => Verdict::Review,
        CheckOutcome::Pass => match (&v.choice, &choice) {
            (None, _) => Verdict::Approve { option: None },
            (Some(spec), Some(result)) if result.confident => {
                match spec.options.iter().find(|o| o.id == result.option) {
                    Some(o) if o.reject => Verdict::Reject { option: Some(o.id.clone()) },
                    Some(o) => Verdict::Approve { option: Some(o.id.clone()) },
                    None => Verdict::Review,
                }
            }
            _ => Verdict::Review,
        },
    };

    Evaluation { verdict, checks, choice }
}

/// All required checks must pass and at least `min_checks_pass` of the card's own
/// checks must pass (default: all of them).
fn checks_outcome(v: &VerifySpec, results: &[CheckResult]) -> CheckOutcome {
    let own = || results.iter().filter(|r| r.id != LIVE_CAPTURE_CHECK_ID);
    let needed = v.min_checks_pass.map_or(v.checks.len(), usize::from);
    let passed = own().filter(|r| r.outcome == CheckOutcome::Pass).count();
    let unsure = own().filter(|r| r.outcome == CheckOutcome::Unsure).count();
    let required = || results.iter().filter(|r| r.required);

    if required().any(|r| r.outcome == CheckOutcome::Fail) || passed + unsure < needed {
        CheckOutcome::Fail
    } else if required().all(|r| r.outcome == CheckOutcome::Pass) && passed >= needed {
        CheckOutcome::Pass
    } else {
        CheckOutcome::Unsure
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::{VerifyChoiceOption, VerifyChoiceSpec};

    fn check(id: &str, required: bool) -> VerifyCheckSpec {
        VerifyCheckSpec {
            id: id.to_string(),
            question: format!("Is {id} visible?"),
            yes_means: None,
            no_means: None,
            required,
            pass_confidence: None,
            fail_confidence: None,
        }
    }

    fn spec(checks: Vec<VerifyCheckSpec>) -> VerifySpec {
        VerifySpec {
            anti_spoof: false,
            checks,
            ..VerifySpec::default()
        }
    }

    fn noul(p: f32) -> DecisionAnswer {
        DecisionAnswer::Noul {
            noul: p,
            confidence: p.max(1.0 - p),
        }
    }

    fn answers(items: &[(&str, DecisionAnswer)]) -> BTreeMap<String, DecisionAnswer> {
        items.iter().map(|(k, a)| (k.to_string(), a.clone())).collect()
    }

    #[test]
    fn check_outcome_uses_directional_confidence() {
        assert_eq!(check_outcome(0.90, 0.85, 0.90), CheckOutcome::Pass);
        assert_eq!(check_outcome(0.05, 0.85, 0.90), CheckOutcome::Fail);
        // Sure enough of no to fail at 0.80 but not at the stricter 0.90.
        assert_eq!(check_outcome(0.15, 0.85, 0.80), CheckOutcome::Fail);
        assert_eq!(check_outcome(0.15, 0.85, 0.90), CheckOutcome::Unsure);
        assert_eq!(check_outcome(0.60, 0.85, 0.90), CheckOutcome::Unsure);
    }

    #[test]
    fn per_check_limits_override_card_and_global_defaults() {
        let mut v = spec(vec![check("a", true), check("b", true)]);
        v.pass_confidence = Some(0.95);
        v.checks[1].pass_confidence = Some(0.70);
        let a = &v.checks[0];
        let b = &v.checks[1];
        assert_eq!(pass_confidence(&v, a), 0.95);
        assert_eq!(pass_confidence(&v, b), 0.70);
        assert_eq!(fail_confidence(&v, a), DEFAULT_FAIL_CONFIDENCE);

        let eval = evaluate(&v, &answers(&[("a", noul(0.97)), ("b", noul(0.75))]));
        assert_eq!(eval.verdict, Verdict::Approve { option: None });
        let eval = evaluate(&v, &answers(&[("a", noul(0.90)), ("b", noul(0.75))]));
        assert_eq!(eval.verdict, Verdict::Review);
    }

    #[test]
    fn required_failure_rejects_and_uncertainty_reviews() {
        let v = spec(vec![check("a", true), check("b", true)]);
        let eval = evaluate(&v, &answers(&[("a", noul(0.99)), ("b", noul(0.02))]));
        assert_eq!(eval.verdict, Verdict::Reject { option: None });
        let eval = evaluate(&v, &answers(&[("a", noul(0.99)), ("b", noul(0.50))]));
        assert_eq!(eval.verdict, Verdict::Review);
        // A missing answer (API error, safety block) never approves or rejects.
        let eval = evaluate(&v, &answers(&[("a", noul(0.99))]));
        assert_eq!(eval.verdict, Verdict::Review);
        assert_eq!(eval.checks[1].p_yes, None);
    }

    #[test]
    fn two_of_three_quorum() {
        let mut v = spec(vec![check("a", false), check("b", false), check("c", false)]);
        v.min_checks_pass = Some(2);
        let eval = evaluate(
            &v,
            &answers(&[("a", noul(0.95)), ("b", noul(0.95)), ("c", noul(0.01))]),
        );
        assert_eq!(eval.verdict, Verdict::Approve { option: None });
        // Two confident failures make the quorum unreachable.
        let eval = evaluate(
            &v,
            &answers(&[("a", noul(0.95)), ("b", noul(0.01)), ("c", noul(0.01))]),
        );
        assert_eq!(eval.verdict, Verdict::Reject { option: None });
        // One pass plus one unsure could still reach two.
        let eval = evaluate(
            &v,
            &answers(&[("a", noul(0.95)), ("b", noul(0.50)), ("c", noul(0.01))]),
        );
        assert_eq!(eval.verdict, Verdict::Review);
    }

    #[test]
    fn live_capture_check_is_required_and_outside_the_quorum() {
        let mut v = spec(vec![check("a", true)]);
        v.anti_spoof = true;
        v.min_checks_pass = Some(1);
        let qs = questions(&v, &BTreeMap::new());
        assert!(qs.contains_key(LIVE_CAPTURE_CHECK_ID));
        let eval = evaluate(
            &v,
            &answers(&[(LIVE_CAPTURE_CHECK_ID, noul(0.02)), ("a", noul(0.99))]),
        );
        assert_eq!(eval.verdict, Verdict::Reject { option: None });

        v.capture = CaptureMode::Audio;
        assert!(!questions(&v, &BTreeMap::new()).contains_key(LIVE_CAPTURE_CHECK_ID));
    }

    fn transport_choice() -> VerifyChoiceSpec {
        let opt = |id: &str, reject: bool| VerifyChoiceOption {
            id: id.to_string(),
            label: id.to_string(),
            criteria: format!("A {id}."),
            reject,
            on_choose: Vec::new(),
        };
        VerifyChoiceSpec {
            prompt: "Which transport is the team riding?".to_string(),
            options: vec![opt("tram", false), opt("ferry", false), opt("other", true)],
            min_confidence: Some(0.70),
        }
    }

    fn choice(option: &str, confidence: f32) -> DecisionAnswer {
        DecisionAnswer::Choice {
            choice: option.to_string(),
            probabilities: BTreeMap::new(),
            confidence,
        }
    }

    #[test]
    fn choice_applies_only_after_checks_pass() {
        let mut v = spec(vec![check("a", true)]);
        v.choice = Some(transport_choice());

        let eval = evaluate(&v, &answers(&[("a", noul(0.99)), ("choice", choice("ferry", 0.9))]));
        assert_eq!(eval.verdict, Verdict::Approve { option: Some("ferry".to_string()) });

        let eval = evaluate(&v, &answers(&[("a", noul(0.99)), ("choice", choice("ferry", 0.5))]));
        assert_eq!(eval.verdict, Verdict::Review);
        assert!(!eval.choice.unwrap().confident);

        let eval = evaluate(&v, &answers(&[("a", noul(0.99)), ("choice", choice("other", 0.9))]));
        assert_eq!(eval.verdict, Verdict::Reject { option: Some("other".to_string()) });

        // A confident choice never overrides a failed check.
        let eval = evaluate(&v, &answers(&[("a", noul(0.01)), ("choice", choice("ferry", 0.99))]));
        assert_eq!(eval.verdict, Verdict::Reject { option: None });
    }

    #[test]
    fn questions_match_the_decisions_api_shape() {
        let mut v = spec(vec![VerifyCheckSpec {
            yes_means: Some("A real {{item}}.".to_string()),
            no_means: Some("No {{item}}, or one on a screen.".to_string()),
            ..check("item", true)
        }]);
        v.checks[0].question = "Is a real {{item}} visible?".to_string();
        v.choice = Some(transport_choice());
        let vars = BTreeMap::from([("item".to_string(), "red postbox".to_string())]);
        let json = serde_json::to_value(questions(&v, &vars)).unwrap();
        assert_eq!(
            json["item"],
            serde_json::json!({
                "type": "noul",
                "instructions": "Is a real red postbox visible?",
                "criteria": {
                    "true_description": "A real red postbox.",
                    "false_description": "No red postbox, or one on a screen."
                }
            })
        );
        assert_eq!(json["choice"]["type"], "choice");
        assert_eq!(json["choice"]["criteria"]["ferry"], "A ferry.");

        let parsed: DecisionAnswer = serde_json::from_value(serde_json::json!({
            "type": "noul", "noul": 0.99, "confidence": 0.99
        }))
        .unwrap();
        assert_eq!(parsed, noul(0.99));
    }
}
