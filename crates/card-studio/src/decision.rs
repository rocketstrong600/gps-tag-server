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
    capture::{media_options, MediaKind, MediaResolution},
    card_type::{CardKind, CardType},
    card_view::interpolate_vars,
    schema::{CaptureMode, CardDef, VerifyCheckSpec, VerifySpec},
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

/// Where an evidence block's bytes come from.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaSource {
    /// Base64 bytes inline in the request.
    Data(String),
    /// A Files API URI, for requests too large to send inline.
    Uri(String),
}

/// One block of a Decisions API request's shared `input`.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum InputBlock {
    Text {
        text: String,
    },
    Image {
        #[serde(flatten)]
        source: MediaSource,
        mime_type: &'static str,
        #[serde(skip_serializing_if = "Option::is_none")]
        resolution: Option<MediaResolution>,
    },
    Video {
        #[serde(flatten)]
        source: MediaSource,
        mime_type: &'static str,
        #[serde(skip_serializing_if = "Option::is_none")]
        resolution: Option<MediaResolution>,
        #[serde(skip_serializing_if = "Option::is_none")]
        processing: Option<VideoProcessing>,
    },
    Audio {
        #[serde(flatten)]
        source: MediaSource,
        mime_type: &'static str,
    },
}

/// A video block's sampling. Custom frame rates need `static` processing.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct VideoProcessing {
    #[serde(rename = "type")]
    pub mode: &'static str,
    pub fps: f32,
}

/// The shared input for one submission: the evidence, read as
/// [`media_options`] says, then the card's context. `mime_type` comes from
/// [`crate::capture::decision_mime`] and `secs` is the clip's recorded length.
///
/// The Gemini guides disagree on whether text goes before or after a single
/// image; the evidence goes first here.
pub fn input(
    kind: MediaKind,
    mime_type: &'static str,
    source: MediaSource,
    secs: f32,
    notes: Vec<String>,
) -> Vec<InputBlock> {
    let options = media_options(kind, secs);
    let evidence = match kind {
        MediaKind::Image => InputBlock::Image {
            source,
            mime_type,
            resolution: options.resolution,
        },
        MediaKind::Video => InputBlock::Video {
            source,
            mime_type,
            resolution: options.resolution,
            processing: options.fps.map(|fps| VideoProcessing { mode: "static", fps }),
        },
        MediaKind::Audio => InputBlock::Audio { source, mime_type },
    };
    std::iter::once(evidence)
        .chain(notes.into_iter().map(|text| InputBlock::Text { text }))
        .collect()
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

/// The text sent with the evidence, one block each: the challenge as the team
/// was given it (so a check can ask about "the task"), the team's label for a
/// recording, marked as their claim, and the card's own `context`.
pub fn notes(
    card: &CardDef,
    checkpoint: &str,
    v: &VerifySpec,
    label: Option<&str>,
    vars: &BTreeMap<String, String>,
) -> Vec<String> {
    let fill = |s: &str| interpolate_vars(s, vars);
    let body = fill(&card.body);
    // Whatever asks for the evidence, it's a card to prove to the team.
    let asked = CardKind::first_or_any(CardType::is_proved).one();
    let mut task = format!("The team's {asked}: {}", fill(&card.title));
    if !body.trim().is_empty() {
        task.push_str(&format!("\n{body}"));
    }
    if let Some(step) = card.checkpoints.iter().find(|c| c.id == checkpoint) {
        task.push_str(&format!("\nThis step: {}", fill(&step.label)));
    }
    let label = label.map(|label| {
        format!(
            "The team says this recording shows the following. They typed it themselves, \
             so judge it against the recording rather than taking it as true:\n{label}"
        )
    });
    let context = v
        .context
        .as_deref()
        .map(str::trim)
        .filter(|c| !c.is_empty())
        .map(fill);
    std::iter::once(task).chain(label).chain(context).collect()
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

/// A Decisions API request body.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct DecisionRequest<'a> {
    pub model: &'a str,
    pub input: Vec<InputBlock>,
    pub questions: BTreeMap<String, DecisionQuestion>,
}

/// The parts of a Decisions API response the game reads.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct DecisionResponse {
    /// Kept as raw JSON so one answer of an unexpected shape can't sink the rest.
    #[serde(default)]
    pub answers: BTreeMap<String, serde_json::Value>,
    #[serde(default)]
    pub usage: Option<DecisionUsage>,
    #[serde(default)]
    pub prompt_feedback: Option<PromptFeedback>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct DecisionUsage {
    #[serde(default)]
    pub total_input_tokens: Option<u64>,
}

/// Set when the API refused the input. No questions are answered then.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct PromptFeedback {
    #[serde(default)]
    pub block_reason: Option<String>,
    #[serde(default)]
    pub block_reason_message: Option<String>,
}

impl DecisionResponse {
    /// The answers this module understands. Anything else is left out, and
    /// [`evaluate`] counts a missing answer as unsure.
    pub fn answers(&self) -> BTreeMap<String, DecisionAnswer> {
        self.answers
            .iter()
            .filter_map(|(key, value)| {
                let answer = serde_json::from_value::<DecisionAnswer>(value.clone()).ok()?;
                let probability = |p: f32| (0.0..=1.0).contains(&p);
                let sane = match &answer {
                    DecisionAnswer::Noul { noul, confidence } => {
                        probability(*noul) && probability(*confidence)
                    }
                    DecisionAnswer::Choice { confidence, .. } => probability(*confidence),
                };
                sane.then(|| (key.clone(), answer))
            })
            .collect()
    }

    /// Why the API refused the input, if it did.
    pub fn blocked(&self) -> Option<String> {
        let feedback = self.prompt_feedback.as_ref()?;
        let reason = feedback.block_reason.as_deref()?;
        Some(match feedback.block_reason_message.as_deref() {
            Some(message) => format!("{reason}: {message}"),
            None => reason.to_string(),
        })
    }
}

/// The shared input for a typed answer, then the [`notes`].
pub fn text_input(answer: &str, notes: Vec<String>) -> Vec<InputBlock> {
    let answer = InputBlock::Text {
        text: format!("The team's typed answer:\n{answer}"),
    };
    std::iter::once(answer)
        .chain(notes.into_iter().map(|text| InputBlock::Text { text }))
        .collect()
}

/// The short reason a team sees with an automatic rejection. It names the
/// first check that failed, the way the card asks it, so the team knows what
/// to fix on the next attempt. A typed answer's checks stay hidden: they
/// often contain the answer itself.
pub fn rejection_reason(
    v: &VerifySpec,
    evaluation: &Evaluation,
    vars: &BTreeMap<String, String>,
) -> String {
    // A typed answer is only ever told it's wrong, so a reason can't give away
    // the right one.
    if v.capture == CaptureMode::Text {
        return WRONG_ANSWER.to_string();
    }
    if let Verdict::Reject { option: Some(id) } = &evaluation.verdict {
        if let Some(option) = v.choice.iter().flat_map(|c| &c.options).find(|o| &o.id == id) {
            return format!("Not accepted: {}", option.label);
        }
    }
    let failed = |required: bool| {
        evaluation
            .checks
            .iter()
            .find(|c| c.outcome == CheckOutcome::Fail && c.required == required)
    };
    match failed(true).or_else(|| failed(false)) {
        Some(c) if c.id == LIVE_CAPTURE_CHECK_ID => {
            "This looks like a screen, a printout or another photo. Capture the real scene."
                .to_string()
        }
        Some(c) => match decision_checks(v).iter().find(|check| check.id == c.id) {
            Some(check) => format!("Not convinced: {}", interpolate_vars(&check.question, vars)),
            None => DEFAULT_REJECTION.to_string(),
        },
        None => DEFAULT_REJECTION.to_string(),
    }
}

const DEFAULT_REJECTION: &str = "The evidence didn't pass this card's checks.";
const WRONG_ANSWER: &str = "That answer wasn't accepted.";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::{VerifyChoiceOption, VerifyChoiceSpec};
    use serde_json::json;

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

    #[test]
    fn input_blocks_match_the_decisions_api() {
        let photo = input(
            MediaKind::Image,
            "image/jpeg",
            MediaSource::Data("AAAA".into()),
            0.0,
            vec!["In Cairns.".into()],
        );
        assert_eq!(
            serde_json::to_value(&photo).unwrap(),
            serde_json::json!([
                {"type": "image", "data": "AAAA", "mime_type": "image/jpeg", "resolution": "ultra_high"},
                {"type": "text", "text": "In Cairns."},
            ])
        );
        let clip = input(MediaKind::Video, "video/webm", MediaSource::Uri("files/abc".into()), 12.0, vec![]);
        assert_eq!(
            serde_json::to_value(&clip).unwrap(),
            serde_json::json!([{
                "type": "video", "uri": "files/abc", "mime_type": "video/webm", "resolution": "high",
                "processing": {"type": "static", "fps": 4.0},
            }])
        );
        let sound = input(MediaKind::Audio, "audio/m4a", MediaSource::Data("BBBB".into()), 5.0, vec![]);
        assert_eq!(
            serde_json::to_value(&sound).unwrap(),
            serde_json::json!([{"type": "audio", "data": "BBBB", "mime_type": "audio/m4a"}])
        );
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

    #[test]
    fn responses_keep_good_answers_and_report_blocks() {
        let body = json!({
            "answers": {
                "statue": { "type": "noul", "noul": 0.97, "confidence": 0.95 },
                "odd": { "type": "score", "score": 1.8 },
                "broken": { "type": "noul", "noul": 7.0, "confidence": 0.5 },
            },
            "usage": { "total_input_tokens": 2304, "total_tokens": 2310 },
        });
        let response: DecisionResponse = serde_json::from_value(body).unwrap();
        assert_eq!(response.answers().len(), 1);
        assert_eq!(response.usage.as_ref().unwrap().total_input_tokens, Some(2304));
        assert_eq!(response.blocked(), None);

        let blocked: DecisionResponse = serde_json::from_value(json!({
            "answers": {},
            "prompt_feedback": { "block_reason": "image_safety" },
        }))
        .unwrap();
        assert_eq!(blocked.blocked().as_deref(), Some("image_safety"));
    }

    #[test]
    fn rejections_name_what_to_fix() {
        let vars = BTreeMap::from([("colour".to_string(), "red".to_string())]);
        let mut v = spec(vec![VerifyCheckSpec {
            question: "Is the {{colour}} object visible?".into(),
            ..check("object", true)
        }]);
        v.capture = CaptureMode::Photo;
        v.anti_spoof = true;
        let judged = |answers| evaluate(&v, &answers);
        let spoof = judged(answers(&[("live-capture", noul(0.02)), ("object", noul(0.99))]));
        assert!(rejection_reason(&v, &spoof, &vars).starts_with("This looks like a screen"));
        let missing = judged(answers(&[("live-capture", noul(0.99)), ("object", noul(0.01))]));
        assert_eq!(
            rejection_reason(&v, &missing, &vars),
            "Not convinced: Is the red object visible?"
        );
        // A riddle's check names the answer, so a wrong answer isn't told it.
        v.capture = CaptureMode::Text;
        let typed = evaluate(&v, &answers(&[("object", noul(0.01))]));
        assert_eq!(rejection_reason(&v, &typed, &vars), "That answer wasn't accepted.");

        let mut transport = spec(vec![]);
        transport.choice = Some(transport_choice());
        let walked = evaluate(&transport, &answers(&[("choice", choice("other", 0.9))]));
        assert!(matches!(walked.verdict, Verdict::Reject { .. }));
        assert_eq!(rejection_reason(&transport, &walked, &vars), "Not accepted: other");
    }

    #[test]
    fn requests_serialize_for_the_api() {
        let request = DecisionRequest {
            model: "gemini-decision-2",
            input: text_input("Esplanade", vec![]),
            questions: BTreeMap::new(),
        };
        assert_eq!(
            serde_json::to_value(&request).unwrap(),
            json!({
                "model": "gemini-decision-2",
                "input": [{ "type": "text", "text": "The team's typed answer:\nEsplanade" }],
                "questions": {},
            })
        );
    }
}
