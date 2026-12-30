//! What the team learns from its cards, drawn on the card that found it: a
//! card in play, or back in the hand with other teams' proof, shows it while
//! it's held up ([`InPlayReading`]), one that answers at once comes back with
//! its answer ([`RevealedCard`]), and the
//! Log drawer's Intel lists them all, each opening its card again
//! ([`TeamIntel`]).
use card_studio::{
    card_drawing::{CardDrawing, CompassDial, HeatGauge, PlaceSign, RangeRing, Reading},
    card_motion::CardInspection,
    card_table::{CardCatalog, CardFaceView, Heat, InPlay, InstanceId, ReturnedProof, SharedProof, TableState},
    card_view::BlankCard,
    schema::CaptureMode,
};
use leptos::prelude::*;

use crate::{
    api::{
        map::get_sectors,
        play::{get_team_intel, PlayOutcome},
        readings::get_google_place,
    },
    duration::ago,
    models::{range_label, Finding, GooglePlace, IntelReport, Sector},
    ui::{
        compass::DowsingCompass,
        error_note, error_text,
        events::{use_live_events, CardFeed, Feed},
        map::{SectorMap, Spot},
        photo::Photo,
    },
};

/// Show what a play or a press of `card` did, and give back the table. An
/// answer goes on the card: the one in the hand if it's still in play, or
/// else the card held up as it was, since it has left the hand. Anything else
/// is said in `note`.
pub fn show_outcome(
    outcome: PlayOutcome,
    card: InstanceId,
    note: RwSignal<String>,
    revealed: RwSignal<Option<IntelReport>>,
) -> TableState {
    let PlayOutcome { table, message, learned } = outcome;
    let held = table.card(card);
    let on_card = held.is_some_and(|c| c.status.in_play.as_ref().is_some_and(|p| p.reading().is_some()));
    let shown = match learned {
        Some(report) if held.is_none() => {
            revealed.try_set(Some(report.into()));
            true
        }
        _ => on_card,
    };
    // `note` belongs to the hand, so it's still there if the card has been
    // put away.
    note.try_set(if shown { String::new() } else { message.unwrap_or_default() });
    table
}

/// What a card in play tells the team, for its reading side.
#[component]
pub fn InPlayReading(
    game_id: i64,
    #[prop(into)] state: Signal<TableState>,
    id: InstanceId,
    #[prop(into)] paused: Signal<bool>,
) -> impl IntoView {
    #[derive(Clone, Copy, PartialEq)]
    enum Kind {
        Compass,
        Heat,
        Proof,
    }
    let in_play = Memo::new(move |_| state.with(|s| s.card(id)?.status.in_play.clone()));
    // Built once for the kind of reading; the numbers change under it.
    let kind = Memo::new(move |_| {
        in_play.with(|p| match p {
            Some(InPlay::Bearing) => Some(Kind::Compass),
            Some(InPlay::Charges { .. }) => Some(Kind::Heat),
            Some(InPlay::Returned { .. }) => Some(Kind::Proof),
            Some(InPlay::Blocker { .. }) | None => None,
        })
    });
    move || match kind.get() {
        None => ().into_any(),
        Some(Kind::Compass) => view! { <DowsingCompass id=id paused=paused /> }.into_any(),
        Some(Kind::Proof) => (move || match in_play.get() {
            Some(InPlay::Returned { proofs }) => Some(view! { <Proofs game_id=game_id proofs=proofs /> }),
            _ => None,
        })
        .into_any(),
        Some(Kind::Heat) => {
            let heats = Memo::new(move |_| match in_play.get() {
                Some(InPlay::Charges { heats, .. }) => heats,
                _ => Vec::new(),
            });
            let total = Memo::new(move |_| match in_play.get() {
                Some(InPlay::Charges { total, .. }) => usize::from(total),
                _ => 0,
            });
            let said = move || match in_play.get() {
                Some(InPlay::Charges { said, .. }) => said,
                _ => String::new(),
            };
            view! {
                <HowHot heats=heats total=total said=Signal::derive(said) />
                <span class="sr-only">"Move, then take another reading."</span>
            }
            .into_any()
        }
    }
}

/// *Thermometer*'s readings, with the last one in a word.
#[component]
fn HowHot(
    #[prop(into)] heats: Signal<Vec<Heat>>,
    #[prop(into)] total: Signal<usize>,
    said: Signal<String>,
) -> impl IntoView {
    let text = move || {
        let level = heats.with(|h| h.last().copied().map(Heat::label).unwrap_or_default());
        after(level, &said.get())
    };
    view! {
        <Reading text=Signal::derive(text) art=move || view! { <HeatGauge heats=heats total=total /> } />
    }
}

/// `summary` without the answer it starts with, when the drawing already gives it.
fn after(headline: &str, summary: &str) -> String {
    let rest = summary.strip_prefix(headline).and_then(|s| s.strip_prefix(": "));
    let Some(rest) = rest.filter(|_| !headline.is_empty()) else {
        return summary.to_string();
    };
    let mut letters = rest.chars();
    letters.next().map(|first| first.to_uppercase().chain(letters).collect()).unwrap_or_default()
}

/// What `report` says, drawn for the card it came from.
fn finding(game_id: i64, report: &IntelReport) -> AnyView {
    let summary = report.summary.clone();
    match report.finding.clone() {
        Finding::Bearing { bearing_deg } => view! {
            <Reading text=summary art=move || view! { <CompassDial bearing=Signal::stored(Some(bearing_deg)) /> }
                extra=move || view! { <p class="reading-hint">"North is at the top."</p> } />
        }
        .into_any(),
        Finding::Temperature { heats, total } => view! {
            <HowHot heats=Signal::stored(heats) total=Signal::stored(usize::from(total)) said=Signal::stored(summary) />
        }
        .into_any(),
        Finding::WithinRadius { radius_m, outcome } => {
            let headline = outcome.map(range_label).unwrap_or_default();
            view! {
                <Reading headline=headline.to_string() text=after(headline, &summary)
                    art=move || view! { <RangeRing radius_m=radius_m outcome=outcome /> } />
            }
            .into_any()
        }
        Finding::NearestPlace { name } => view! {
            <Reading text=summary art=move || view! { <PlaceSign name=name.clone() /> } />
        }
        .into_any(),
        Finding::GooglePlace { place } => view! { <FromGoogle report=report.id place=place summary=summary /> }.into_any(),
        Finding::Sector { sectors, drawn } => view! {
            <Reading text=summary art=move || view! {
                <IntelMap game_id=game_id drawn=drawn.clone() answer=sectors.clone() spots=Vec::new() />
            } />
        }
        .into_any(),
        Finding::SharedEvidence(proof) => {
            let proofs = vec![ReturnedProof { team: String::new(), proof }];
            view! { <Proofs game_id=game_id proofs=proofs summary=summary /> }.into_any()
        }
        Finding::Words => view! { <Reading text=summary /> }.into_any(),
    }
}

/// A place from Google Maps, with the credit its rules ask for. One read back
/// from the Log comes without its name, which is asked for as the card opens.
#[component]
fn FromGoogle(report: i64, place: Option<GooglePlace>, summary: String) -> impl IntoView {
    let asked = place.is_none().then(|| LocalResource::new(move || get_google_place(report)));
    let known = StoredValue::new(place);
    let answer = Memo::new(move |_| known.get_value().map(Ok).or_else(|| asked?.get()));
    let found = move || answer.get().and_then(Result::ok);
    let failed = Memo::new(move |_| answer.with(|a| matches!(a, Some(Err(_)))));
    let text = move || match answer.get() {
        Some(Err(e)) => error_text(&e),
        _ => summary.clone(),
    };
    let extra = move || match failed.get() {
        true => view! {
            <button type="button" class="reading-button" on:click=move |_| if let Some(asked) = asked { asked.refetch() }>
                "Try again"
            </button>
        }
        .into_any(),
        false => view! {
            <p class="reading-credit">
                <span translate="no">"Google Maps"</span>
                {move || found().map(|p| p.providers.iter().map(|by| format!(", {by}")).collect::<String>())}
            </p>
        }
        .into_any(),
    };
    view! {
        <Reading text=Signal::derive(text) extra=move || extra
            // A blank name keeps the pin still until the real one comes.
            art=move || move || view! { <PlaceSign name=found().map_or("\u{a0}".into(), |p| p.name) /> } />
    }
}

/// "Red", "Red and Green" or "Red, Green and Gold", each team once.
fn names(proofs: &[ReturnedProof]) -> String {
    let mut teams: Vec<&str> = Vec::new();
    for proof in proofs {
        if !teams.contains(&proof.team.as_str()) {
            teams.push(&proof.team);
        }
    }
    match teams.as_slice() {
        [all @ .., last] if !all.is_empty() => format!("{} and {last}", all.join(", ")),
        _ => teams.concat(),
    }
}

/// Proof other teams sent for a card: what they recorded, where they were,
/// and what they typed. Everyone's place is on one map, by name when there's
/// more than one of them. `summary` says what it is when it isn't enough to
/// name the teams.
#[component]
fn Proofs(game_id: i64, proofs: Vec<ReturnedProof>, #[prop(optional, into)] summary: Option<String>) -> impl IntoView {
    let several = proofs.len() > 1;
    let mut text = summary.unwrap_or_else(|| format!("From {}.", names(&proofs)));
    if let [ReturnedProof { proof: SharedProof { fix: Some(fix), .. }, .. }] = proofs.as_slice() {
        text.push_str(&format!(" Located to within {:.0} m.", fix.accuracy_m));
    }
    let spots: Vec<Spot> = proofs
        .iter()
        .filter_map(|p| {
            let name = if several { p.team.clone() } else { String::new() };
            Some(Spot { at: p.proof.fix?, name })
        })
        .collect();
    let art = move || {
        let recorded = proofs
            .iter()
            .filter_map(|p| p.proof.media.map(|media| recording(media, if several { &p.team } else { "" })))
            .collect_view();
        let map = (!spots.is_empty()).then(|| view! {
            <IntelMap game_id=game_id drawn=Vec::new() answer=Vec::new() spots=spots.clone() />
        });
        let answers = proofs
            .iter()
            .filter_map(|p| {
                let who = if several { p.team.clone() } else { "They".to_string() };
                let answer = p.proof.answer.clone()?;
                Some(view! { <p class="reading-quote">{who}" answered: " <q>{answer}</q></p> })
            })
            .collect_view();
        view! { {recorded}{map}{answers} }
    };
    view! { <Reading text=text art=art /> }
}

/// What `team` recorded for a card, to look at or play back.
fn recording((id, capture): (i64, CaptureMode), team: &str) -> AnyView {
    let src = format!("/api/media/{id}");
    let whose = if team.is_empty() { "Their".to_string() } else { format!("{team}'s") };
    match capture {
        CaptureMode::Photo => view! { <Photo src=src alt=format!("{whose} photo") class="reading-media" /> }.into_any(),
        CaptureMode::Video => view! {
            <video class="reading-media" src=src controls playsinline preload="metadata"></video>
        }
        .into_any(),
        _ => view! { <audio class="reading-media" src=src controls preload="metadata"></audio> }.into_any(),
    }
}

/// The sectors *Echo* looked at (`drawn`) with its answer picked out, or
/// the game's sectors now behind where a team sent its proof from.
#[component]
fn IntelMap(game_id: i64, drawn: Vec<Sector>, answer: Vec<Sector>, spots: Vec<Spot>) -> impl IntoView {
    if !drawn.is_empty() {
        return view! { <SectorMap sectors=drawn answer=answer spots=spots /> }.into_any();
    }
    let live = use_live_events();
    let current = LocalResource::new(move || {
        live.version(Feed::Sectors(game_id));
        get_sectors()
    });
    let sectors = Signal::derive(move || current.get().and_then(Result::ok).unwrap_or_default());
    view! { <SectorMap sectors=sectors answer=answer spots=spots /> }.into_any()
}

/// The report's card, held up with its answer drawn on it: after the play
/// that found it out, or from the Log drawer. Belongs inside the table's
/// catalog.
#[component]
pub fn RevealedCard(
    game_id: i64,
    revealed: RwSignal<Option<IntelReport>>,
    #[prop(into)] now: Signal<i64>,
) -> impl IntoView {
    let catalog = expect_context::<StoredValue<CardCatalog>>();
    move || {
        let report = revealed.get()?;
        let front = RwSignal::new(false);
        let at = report.created_at;
        let title = report.title.clone();
        // A card the catalog can't draw, or that has gone, leaves its answer on
        // a blank one.
        let face = report.face.clone().filter(|face| catalog.with_value(|c| c.draws(face)));
        let has_front = face.is_some();
        let content = ViewFn::from(move || finding(game_id, &report));
        let shown = Signal::derive(move || !front.get());
        let card = match face {
            Some(face) => view! {
                <CardFaceView face=Signal::stored(Some(face)) drawing=Some(CardDrawing { shown, content }) />
            }
            .into_any(),
            None => view! { <BlankCard title=title.clone() content=content /> }.into_any(),
        };
        Some(view! {
            <CardInspection label=title on_close=Callback::new(move |()| revealed.set(None))>
                <div class="inspection-face revealed">{card}</div>
                <div class="inspect-actions">
                    {has_front.then(|| view! {
                        <button on:click=move |_| front.update(|f| *f = !*f)>
                            {move || if front.get() { "Answer" } else { "Front" }}
                        </button>
                    })}
                </div>
                <p class="inspect-hint">{move || ago(now.get() - at)}</p>
            </CardInspection>
        })
    }
}

/// What the team has learned from its cards, newest first: readings,
/// bearings, places, and proof other teams sent for cards the team played.
/// Each opens its card with the answer on it. Only the team and the
/// Gamemasters can see them.
#[component]
pub fn TeamIntel(
    game_id: i64,
    team_id: i64,
    #[prop(into)] now: Signal<i64>,
    /// Holds up a report's card.
    revealed: RwSignal<Option<IntelReport>>,
) -> impl IntoView {
    let live = use_live_events();
    let reports = LocalResource::new(move || {
        live.version(CardFeed::Intel { game_id, team_id });
        get_team_intel()
    });
    move || {
        reports.get().map(|result| match result {
            Err(e) => error_note(&e),
            Ok(list) if list.is_empty() => ().into_any(),
            Ok(list) => view! {
                <section class="card space-y-3" aria-labelledby="team-intel">
                    <h2 id="team-intel" class="section-title">"Intel"</h2>
                    <div class="scroll-list log-list">
                        {list.into_iter().map(|report| {
                            let at = report.created_at;
                            let title = report.title.clone();
                            let summary = report.summary.clone();
                            view! {
                                <button type="button" class="intel-row" aria-haspopup="dialog"
                                    on:click=move |_| revealed.set(Some(report.clone().into()))>
                                    <span class="min-w-0 space-y-0.5">
                                        <span class="block font-medium text-slate-100">{title}</span>
                                        <span class="block meta-text">{summary}</span>
                                    </span>
                                    <span class="shrink-0 font-mono text-[11px] tabular-nums text-slate-400">
                                        {move || ago(now.get() - at)}
                                    </span>
                                </button>
                            }
                        }).collect_view()}
                    </div>
                </section>
            }
            .into_any(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{after, names, ReturnedProof};

    #[test]
    fn everyone_who_answered_is_named_once() {
        let from = |teams: &[&str]| {
            let proofs: Vec<_> = teams.iter().map(|t| ReturnedProof { team: t.to_string(), ..Default::default() }).collect();
            names(&proofs)
        };
        assert_eq!(from(&["Red"]), "Red");
        assert_eq!(from(&["Red", "Red"]), "Red");
        assert_eq!(from(&["Red", "Green"]), "Red and Green");
        assert_eq!(from(&["Red", "Green", "Gold"]), "Red, Green and Gold");
    }

    #[test]
    fn the_answer_isnt_said_twice() {
        assert_eq!(after("Yes", "Yes: The Box is within 50 m of you."), "The Box is within 50 m of you.");
        assert_eq!(after("Hot", "Hot: reading 2 of 4. Based"), "Reading 2 of 4. Based");
        assert_eq!(after("", "Starting reading taken."), "Starting reading taken.");
        // Only a whole answer is dropped.
        assert_eq!(after("Hot", "Hotter: reading 2 of 4."), "Hotter: reading 2 of 4.");
    }
}
