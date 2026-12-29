//! The card code with a game that isn't GPS Tag. It has one side, holds
//! nothing, and shares no card type or effect with it.
#![cfg(feature = "ssr")]
use card_studio::{
    card_game::{install, CardGame},
    card_type::CardKind,
    effect::EffectKind,
    registry::{self, EntryDef},
    schema::{validate_pack, CardDef, PackManifest, ValidationReport},
};
use serde_json::{json, Value};

const GAME: &str = r##"
name = "Assassin"

[[roles]]
id = "assassin"
name = "Assassin"
plural = "Assassins"

[[types]]
id = "mission"
name = "Mission"
plural = "Missions"
colour = "cyan"
get = "draw"
stock = "limited"
use = "prove"
target = "never"
can_pass = true
hand_limit = 2
starting = 1

[[types]]
id = "poison"
name = "Poison"
plural = "Poisons"
colour = "emerald"
get = "mystery"
stock = "limited"
use = "play"
target = "required"
hostile = true
hand_limit = 3
[types.odds]
rarity_sigma = 15.0
steps = [{ spend = 10, rarity = 30.0, backfire = 0.2 }]

[[types]]
id = "gadget"
name = "Gadget"
plural = "Gadgets"
colour = "amber"
get = "shop"
stock = "unlimited"
use = "play"
target = "optional"

[[effects]]
id = "jam"
label = "Jammer"
summary = "The target can't use gadgets."
does = { block_cards = "gadget" }

[[effects]]
id = "tip_off"
label = "Tip-off"
summary = "Says where your target was a while ago."
fits = "helpful"
fields = [{ key = "mins_ago", label = "Minutes ago", kind = "integer", min = 1, start = 5 }]
"##;

/// Words that only GPS Tag has.
const GPS_TAG: [&str; 8] = ["hunt", "the box", "curse", "challenge", "power-up", "power up", "immun", "signature"];

fn card(id: &str, kind: &str, more: Value) -> Value {
    let mut card = json!({ "id": id, "kind": kind, "template": "plain", "title": id, "body": "Do it." });
    card.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
    card
}

fn check(cards: &[Value]) -> ValidationReport {
    let manifest: PackManifest = toml::from_str(
        "[pack]\nid = \"spies\"\nname = \"Spies\"\n[templates.plain]\nfront_image = \"f.svg\"\nback_image = \"b.svg\"\n",
    )
    .unwrap();
    let cards: Vec<CardDef> = cards.iter().map(|c| serde_json::from_value(c.clone()).unwrap()).collect();
    validate_pack(&manifest, &cards, &["f.svg", "b.svg"].map(String::from).into())
}

fn names_gps_tag(words: &str) -> bool {
    let words = words.to_lowercase();
    GPS_TAG.iter().any(|word| words.contains(word))
}

#[test]
fn another_game_has_cards_of_its_own() {
    install(CardGame::parse(GAME).unwrap());
    let good = check(&[
        card("tail", "mission", json!({ "verify": { "reviewer": "gm_only" }, "economy": { "reward_cash": 20 } })),
        card("jammed", "poison", json!({
            "rarity": 40, "targeting": { "target": "any_team" }, "effects": [{ "type": "jam", "duration_secs": 60 }],
        })),
        card("wiretap", "gadget", json!({
            "economy": { "cost_cash": 15 }, "effects": [{ "type": "tip_off", "mins_ago": 10 }],
            "on_play": [{ "type": "grant_poison_card", "count": 1 }],
        })),
    ]);
    assert_eq!((good.errors, good.warnings), (vec![], vec![]));

    let gadget = CardKind::find("gadget").unwrap();
    assert_eq!(EffectKind::blocking(gadget).map(|e| e.label.clone()).collect::<Vec<_>>(), ["Jammer"]);

    // It has nothing of GPS Tag's to read.
    for (kind, more, problem) in [
        ("curse", json!({}), "mission"),
        ("poison", json!({ "targeting": { "target": "hunted" } }), "any_team"),
        ("gadget", json!({ "effects": [{ "type": "lethargy", "duration_secs": 9 }] }), "jam, tip_off"),
        ("gadget", json!({ "on_play": [{ "type": "grant_curse_card" }] }), "grant_poison_card"),
    ] {
        let error = serde_json::from_value::<CardDef>(card("odd", kind, more)).unwrap_err().to_string();
        assert!(error.contains(problem), "{error}");
    }

    // Nor does Card Studio or the validator speak of any of it.
    let said = |e: &EntryDef| {
        let fields = e.fields.iter().map(|f| format!("{}: {}", f.label, f.help));
        std::iter::once(format!("{}: {}", e.label, e.summary)).chain(fields).collect::<Vec<_>>()
    };
    let entries = [registry::effects(), registry::actions(), registry::play_inputs()];
    let forms = entries.into_iter().flatten().flat_map(said);
    let bad = check(&[
        card("a", "mission", json!({ "effects": [{ "type": "jam", "duration_secs": 0 }], "targeting": { "target": "any_team" } })),
        card("b", "poison", json!({ "standing": true, "effects": [{ "type": "tip_off", "mins_ago": 0 }] })),
        card("c", "gadget", json!({ "rarity": 5, "used_by": "assassin", "targeting": { "target": "any_team", "deadline_secs": 0 } })),
    ]);
    assert!(bad.errors.len() > 3, "{:?}", bad.errors);
    let leaks: Vec<_> = forms.chain(bad.errors).chain(bad.warnings).filter(|words| names_gps_tag(words)).collect();
    assert!(leaks.is_empty(), "{leaks:#?}");
}
