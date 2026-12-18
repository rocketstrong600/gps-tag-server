//! Draw-time variables (`[cards.vars]`), rolled once when a copy is drawn and
//! stored with it so *Find a {{item}}* keeps its item for that team.
use std::collections::BTreeMap;

use rand::{seq::IndexedRandom, Rng};

use crate::schema::{CardDef, CardVarSpec};

/// Roll every variable on `card`. `pick` wins over `pattern` when both are set.
pub fn roll_vars(
    card: &CardDef,
    rng: &mut impl Rng,
) -> Result<BTreeMap<String, String>, PatternError> {
    card.vars
        .iter()
        .map(|(key, spec)| Ok((key.clone(), roll(spec, rng)?)))
        .collect()
}

fn roll(spec: &CardVarSpec, rng: &mut impl Rng) -> Result<String, PatternError> {
    if let Some(choice) = spec.pick.as_deref().and_then(|p| p.choose(rng)) {
        return Ok(choice.clone());
    }
    match spec.pattern.as_deref().map(str::trim) {
        Some(pattern) if !pattern.is_empty() => Ok(Pattern::parse(pattern)?.generate(rng)),
        _ => Err(PatternError::Empty),
    }
}

/// The small generator behind `pattern`, e.g. `"[A-Z]{2}[0-9]{2}"` for a number
/// plate. It supports literal characters, `\` escapes, character classes with
/// ranges (`[A-Z0-9-]`) and repeats (`{3}` or `{2,4}`). It generates text; it
/// doesn't match it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pattern(Vec<Piece>);

#[derive(Clone, Debug, PartialEq, Eq)]
struct Piece {
    choices: Vec<char>,
    /// `{min,max}` when the piece has a repeat; once otherwise.
    repeat: Option<(u8, u8)>,
}

impl Piece {
    fn times(&self) -> (u8, u8) {
        self.repeat.unwrap_or((1, 1))
    }
}

/// Limits that keep a typo or a hostile import from producing a wall of text or
/// a huge allocation: one repeat, one class, and the whole generated value.
const MAX_REPEAT: u8 = 32;
const MAX_CLASS: usize = 256;
const MAX_LENGTH: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PatternError {
    Empty,
    UnclosedClass,
    EmptyClass,
    ClassTooLarge,
    BackwardsRange(char, char),
    UnclosedRepeat,
    BadRepeat(String),
    RepeatWithoutCharacter,
    TrailingEscape,
    TooLong,
}

impl std::fmt::Display for PatternError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Empty => f.write_str("needs a non-empty `pick` list or `pattern`"),
            Self::UnclosedClass => f.write_str("pattern has a `[` without a closing `]`"),
            Self::EmptyClass => f.write_str("pattern has an empty `[]`"),
            Self::ClassTooLarge => {
                write!(f, "pattern class `[…]` has more than {MAX_CLASS} characters")
            }
            Self::BackwardsRange(a, b) => write!(f, "pattern range `{a}-{b}` runs backwards"),
            Self::UnclosedRepeat => f.write_str("pattern has a `{` without a closing `}`"),
            Self::BadRepeat(r) => write!(
                f,
                "pattern repeat `{{{r}}}` must be `{{n}}` or `{{min,max}}` with max at most {MAX_REPEAT}"
            ),
            Self::RepeatWithoutCharacter => {
                f.write_str("pattern repeat `{…}` has nothing to repeat")
            }
            Self::TrailingEscape => f.write_str("pattern ends with a lone `\\`"),
            Self::TooLong => {
                write!(f, "pattern can generate more than {MAX_LENGTH} characters")
            }
        }
    }
}

impl std::error::Error for PatternError {}

impl Pattern {
    pub fn parse(pattern: &str) -> Result<Self, PatternError> {
        let mut pieces: Vec<Piece> = Vec::new();
        let mut chars = pattern.chars();
        while let Some(c) = chars.next() {
            let choices = match c {
                '[' => class(&mut chars)?,
                '{' => {
                    let last = pieces
                        .last_mut()
                        .filter(|p| p.repeat.is_none())
                        .ok_or(PatternError::RepeatWithoutCharacter)?;
                    last.repeat = Some(repeat(&mut chars)?);
                    continue;
                }
                '\\' => vec![chars.next().ok_or(PatternError::TrailingEscape)?],
                _ => vec![c],
            };
            pieces.push(Piece {
                choices,
                repeat: None,
            });
        }
        if pieces.is_empty() {
            return Err(PatternError::Empty);
        }
        let longest: usize = pieces.iter().map(|p| usize::from(p.times().1)).sum();
        if longest > MAX_LENGTH {
            return Err(PatternError::TooLong);
        }
        Ok(Self(pieces))
    }

    pub fn generate(&self, rng: &mut impl Rng) -> String {
        let mut out = String::new();
        for piece in &self.0 {
            let (min, max) = piece.times();
            for _ in 0..rng.random_range(min..=max) {
                out.push(*piece.choices.choose(rng).expect("classes are never empty"));
            }
        }
        out
    }
}

/// The characters in `[...]`, after the opening bracket.
fn class(chars: &mut std::str::Chars<'_>) -> Result<Vec<char>, PatternError> {
    let mut choices = Vec::new();
    loop {
        let c = match chars.next().ok_or(PatternError::UnclosedClass)? {
            ']' => break,
            '\\' => chars.next().ok_or(PatternError::TrailingEscape)?,
            c => c,
        };
        // `a-z` is a range; a `-` first or last is literal.
        let mut ahead = chars.clone();
        let end = match (ahead.next(), ahead.next()) {
            (Some('-'), Some(end)) if end != ']' => {
                *chars = ahead;
                end
            }
            _ => c,
        };
        if end < c {
            return Err(PatternError::BackwardsRange(c, end));
        }
        // Count before expanding, so a range like `[\0-\u{10FFFF}]` never allocates.
        if choices.len() + (u32::from(end) - u32::from(c)) as usize >= MAX_CLASS {
            return Err(PatternError::ClassTooLarge);
        }
        choices.extend(c..=end);
    }
    choices.sort_unstable();
    choices.dedup();
    if choices.is_empty() {
        return Err(PatternError::EmptyClass);
    }
    Ok(choices)
}

/// `n}` or `min,max}`, after the opening brace.
fn repeat(chars: &mut std::str::Chars<'_>) -> Result<(u8, u8), PatternError> {
    let mut body = String::new();
    loop {
        match chars.next().ok_or(PatternError::UnclosedRepeat)? {
            '}' => break,
            c => body.push(c),
        }
    }
    let bad = || PatternError::BadRepeat(body.clone());
    let number = |s: &str| s.trim().parse::<u8>().map_err(|_| bad());
    let (min, max) = match body.split_once(',') {
        Some((min, max)) => (number(min)?, number(max)?),
        None => (number(&body)?, number(&body)?),
    };
    if min > max || max == 0 || max > MAX_REPEAT {
        return Err(bad());
    }
    Ok((min, max))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::test_card;
    use rand::{rngs::StdRng, SeedableRng};

    #[test]
    fn patterns_generate_matching_text() {
        let mut rng = StdRng::seed_from_u64(3);
        let plate = Pattern::parse("[A-Z]{2}[0-9]{2}").unwrap();
        for _ in 0..100 {
            let s = plate.generate(&mut rng);
            let c: Vec<char> = s.chars().collect();
            assert_eq!(c.len(), 4, "{s}");
            assert!(
                c[..2].iter().all(char::is_ascii_uppercase)
                    && c[2..].iter().all(char::is_ascii_digit)
            );
        }
        let mixed = Pattern::parse(r"Bus \{[0-9]{1,3}\}[-x]").unwrap();
        for _ in 0..100 {
            let s = mixed.generate(&mut rng);
            let digits = s.trim_start_matches("Bus {").split('}').next().unwrap();
            assert!(
                (1..=3).contains(&digits.len()) && digits.chars().all(|c| c.is_ascii_digit()),
                "{s}"
            );
            assert!(s.ends_with("}-") || s.ends_with("}x"), "{s}");
        }
    }

    #[test]
    fn bad_patterns_are_rejected() {
        use PatternError::*;
        for (pattern, error) in [
            ("", Empty),
            ("[A-Z", UnclosedClass),
            ("[]", EmptyClass),
            ("[Z-A]", BackwardsRange('Z', 'A')),
            ("A{99}", BadRepeat("99".into())),
            ("A{3,1}", BadRepeat("3,1".into())),
            ("A{x}", BadRepeat("x".into())),
            ("{2}", RepeatWithoutCharacter),
            ("A{2}{3}", RepeatWithoutCharacter),
            ("AB\\", TrailingEscape),
            ("A{2", UnclosedRepeat),
            ("A{1}{3}", RepeatWithoutCharacter),
            ("[\u{0}-\u{10FFFF}]", ClassTooLarge),
            ("[A-Z]{32}[0-9]{32}X", TooLong),
        ] {
            assert_eq!(Pattern::parse(pattern), Err(error), "{pattern:?}");
        }
    }

    #[test]
    fn vars_roll_from_pick_or_pattern() {
        let card = test_card(serde_json::json!({
            "vars": {
                "item": { "pick": ["red postbox", "yellow umbrella"] },
                "plate": { "pattern": "[A-Z]{3}" },
            },
        }));
        let mut rng = StdRng::seed_from_u64(5);
        let mut items = std::collections::BTreeSet::new();
        for _ in 0..50 {
            let vars = roll_vars(&card, &mut rng).unwrap();
            assert_eq!(vars["plate"].len(), 3);
            items.insert(vars["item"].clone());
        }
        assert_eq!(items.len(), 2, "both picks come up");
        let broken = test_card(serde_json::json!({ "vars": { "item": {} } }));
        assert_eq!(roll_vars(&broken, &mut rng), Err(PatternError::Empty));
    }
}
