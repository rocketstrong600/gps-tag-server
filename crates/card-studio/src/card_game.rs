//! The game the cards are for. It says what kinds of card it has in a file
//! (see `docs/CARD_GAME.md`), and the card code asks it instead of naming
//! anything of one game's.
//!
//! A program runs one game, so what's in the file stays the same for as long as
//! it runs. The server reads it and calls [`install`] as it starts, and puts
//! [`CardGameData`] in every page, where the browser's [`install_from_page`]
//! picks it up. Both come before anything reads a card.
use std::{collections::BTreeMap, sync::OnceLock};

use leptos::prelude::*;
use serde::{Deserialize, Serialize};

use crate::{card_type::CardType, effect::EffectDef, role::RoleDef, schema::default_channels};

/// What the card code knows about a game.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CardGame {
    /// What the game is called, for page titles and plain card backs.
    pub name: String,
    /// The sides a team can be on. The first is where most teams are.
    pub roles: Vec<RoleDef>,
    /// The channels every pack has, as a pack writes them: what they say can
    /// depend on the roles. See [`default_channels`].
    #[serde(default)]
    pub(crate) channels: BTreeMap<String, serde_json::Value>,
    /// Its card types, in the order piles, hands and lists show them.
    pub types: Vec<CardType>,
    /// What a played card can do, in the order Card Studio lists them.
    #[serde(default)]
    pub effects: Vec<EffectDef>,
    /// Cards that Card Studio can fill in at a press.
    #[serde(default)]
    pub recipes: Vec<Recipe>,
}

/// A card's usual settings, for Card Studio.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Recipe {
    pub name: String,
    /// The id of the card type it makes.
    pub kind: String,
    /// The settings, as a pack writes them.
    pub card: serde_json::Map<String, serde_json::Value>,
}

impl CardGame {
    #[cfg(feature = "ssr")]
    pub fn parse(text: &str) -> Result<Self, String> {
        let game: Self = toml::from_str(text).map_err(|e| e.to_string())?;
        game.check()?;
        Ok(game)
    }

    #[cfg(feature = "ssr")]
    fn check(&self) -> Result<(), String> {
        crate::role::check(&self.roles)?;
        if self.types.is_empty() || self.types.len() > usize::from(u8::MAX) {
            return Err("A game needs between 1 and 255 card types".into());
        }
        for (i, t) in self.types.iter().enumerate() {
            t.check().map_err(|problem| format!("Card type '{}': {problem}", t.id))?;
            if let Some(odds) = &t.odds {
                odds.validate(t).map_err(|problem| format!("Card type '{}': {problem}", t.id))?;
            }
            if self.types[..i].iter().any(|other| other.id == t.id) {
                return Err(format!("There are two card types called '{}'", t.id));
            }
        }
        if let Some(recipe) = self.recipes.iter().find(|r| self.types.iter().all(|t| t.id != r.kind)) {
            return Err(format!("Recipe '{}' is for a card type the game doesn't have", recipe.name));
        }
        crate::effect::check(&self.effects, &self.types, &self.roles)
    }
}

static GAME: OnceLock<CardGame> = OnceLock::new();

/// Set the game, before anything reads a card. Only the first call counts, so
/// tests can each make it.
pub fn install(game: CardGame) {
    GAME.get_or_init(|| game);
    // Can't be read before the roles are in place. Better a panic now than in a pack.
    default_channels();
}

/// The game the cards are for.
pub fn card_game() -> &'static CardGame {
    #[cfg(test)]
    let game = GAME.get_or_init(tests::sample);
    #[cfg(not(test))]
    let game = GAME
        .get()
        .expect("a card is read before card_game::install was called");
    game
}

const PAGE_DATA: &str = "card-game";

/// The game for the browser. Goes in the page's `<head>`.
#[component]
pub fn CardGameData() -> impl IntoView {
    // `<` would end the script early if a name had `</script>` in it.
    let json = serde_json::to_string(card_game())
        .expect("the card game serializes")
        .replace('<', "\\u003c");
    view! { <script type="application/json" id=PAGE_DATA inner_html=json></script> }
}

/// Take the game from the page. Call it before hydrating.
#[cfg(feature = "hydrate")]
pub fn install_from_page() {
    let game = web_sys::window()
        .and_then(|w| w.document())
        .and_then(|d| d.get_element_by_id(PAGE_DATA))
        .and_then(|el| el.text_content())
        .and_then(|json| serde_json::from_str(&json).ok())
        .expect("the page has the card game");
    install(game);
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// The game this crate's own tests use: GPS Tag.
    pub(crate) fn sample() -> CardGame {
        CardGame::parse(include_str!("../../../card-game.toml")).expect("card-game.toml")
    }

    /// The sample with one line of it changed.
    pub(crate) fn changed(from: &str, to: &str) -> Result<CardGame, String> {
        let file = include_str!("../../../card-game.toml");
        assert!(file.contains(from), "{from}");
        CardGame::parse(&file.replacen(from, to, 1))
    }

    /// Words that packs and databases already hold, which mean the same in any
    /// game. Nobody playing sees them.
    const ALREADY_STORED: [&str; 8] = [
        "not_during_tag_immunity",
        "\"curse\"",
        "'curse'",
        "\"powerup\"",
        "game_curse_channels",
        "team_challenge_locks",
        "\"assign_challenge\"",
        "'assign_challenge'",
    ];
    /// Effects whose ids are everyday words of map code.
    const MAP_WORDS: [&str; 2] = ["bearing", "sector"];

    /// Everything the file names that only this game would.
    fn named_by_the_game() -> Vec<String> {
        let game = card_game();
        let types = game.types.iter().flat_map(|t| [&t.id, &t.name]);
        let roles = game.roles.iter().flat_map(|r| [&r.id, &r.name].into_iter().chain(&r.holds).chain(&r.near).chain(&r.immunity));
        let effects = game.effects.iter().filter(|e| e.does.is_none() && !MAP_WORDS.contains(&&*e.id)).map(|e| &e.id);
        types.chain(roles).chain(effects).map(|word| plain(word)).collect()
    }

    fn plain(words: &str) -> String {
        words.to_lowercase().replace(['-', '_', ' '], "")
    }

    #[test]
    fn the_card_code_names_nothing_of_a_game() {
        let words = named_by_the_game();
        let mut named = Vec::new();
        let mut dirs = ["src", "style"].map(|dir| std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(dir)).to_vec();
        while let Some(dir) = dirs.pop() {
            for path in std::fs::read_dir(dir).unwrap().map(|entry| entry.unwrap().path()) {
                if path.is_dir() {
                    dirs.push(path);
                    continue;
                }
                let mut test_code = false;
                for (at, line) in std::fs::read_to_string(&path).unwrap().lines().enumerate() {
                    if test_code {
                        test_code = line != "}";
                        continue;
                    }
                    test_code = line == "#[cfg(test)]";
                    let code = line.split("//").next().unwrap().to_owned();
                    let code = plain(&ALREADY_STORED.iter().fold(code, |code, word| code.replace(word, "")));
                    if words.iter().any(|word| code.contains(word)) {
                        named.push(format!("{}:{}: {}", path.display(), at + 1, line.trim()));
                    }
                }
            }
        }
        assert!(named.is_empty(), "ask the game what it's like instead:\n{}", named.join("\n"));
    }

    #[test]
    fn the_browser_gets_the_same_game() {
        let json = serde_json::to_string(&sample()).unwrap();
        assert_eq!(serde_json::from_str::<CardGame>(&json).unwrap(), sample());
    }
}
