//! What the team learns from its cards, drawn on the card that found it: a
//! card in play, or back in the hand with other teams' proof, shows it while
//! it's held up ([`InPlayReading`]), one that answers at once comes back with
//! its answer ([`RevealedCard`]), and [`TeamIntel`] lists them all, each
//! opening its card again. The game draws what only it can find out
//! ([`HandScreen::finding`](super::HandScreen::finding)).
use flow::{
    duration::ago,
    live::use_live_events,
    ui::{error_note, Photo},
};
use leptos::prelude::*;

use super::screen::{Screen, Spot};
use crate::{
    api::play::{get_team_intel, PlayOutcome},
    card_drawing::{CardDrawing, HeatGauge, Reading},
    card_motion::CardInspection,
    card_table::{CardCatalog, CardFaceView, Heat, InPlay, InstanceId, ReturnedProof, SharedProof, TableState},
    card_view::BlankCard,
    events::CardFeed,
    model::{Report, SHARED_PROOF},
    schema::CaptureMode,
};

/// Show what a play or a press of `card` did, and give back the table. An
/// answer goes on the card: the one in the hand if it's still in play, or
/// else the card held up as it was, since it has left the hand. Anything else
/// is said in `note`.
pub fn show_outcome(
    outcome: PlayOutcome,
    card: InstanceId,
    note: RwSignal<String>,
    revealed: RwSignal<Option<Report>>,
) -> TableState {
    let PlayOutcome { table, message, learned } = outcome;
    let held = table.card(card);
    let on_card = held.is_some_and(|c| c.status.in_play.as_ref().is_some_and(|p| p.reading().is_some()));
    let shown = match learned {
        Some(report) if held.is_none() => {
            revealed.try_set(Some(report));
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
        Some(Kind::Compass) => Screen::get().bearing(id, paused),
        Some(Kind::Proof) => (move || match in_play.get() {
            Some(InPlay::Returned { proofs }) => Some(view! { <Proofs proofs=proofs /> }),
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

/// Every reading so far of a card that takes several, with the last one in a word.
#[component]
pub fn HowHot(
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
pub fn after(headline: &str, summary: &str) -> String {
    let rest = summary.strip_prefix(headline).and_then(|s| s.strip_prefix(": "));
    let Some(rest) = rest.filter(|_| !headline.is_empty()) else {
        return summary.to_string();
    };
    let mut letters = rest.chars();
    letters.next().map(|first| first.to_uppercase().chain(letters).collect()).unwrap_or_default()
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
fn Proofs(proofs: Vec<ReturnedProof>, #[prop(optional, into)] summary: Option<String>) -> impl IntoView {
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
    let screen = Screen::get();
    let art = move || {
        let recorded = proofs
            .iter()
            .filter_map(|p| p.proof.media.map(|media| recording(media, if several { &p.team } else { "" })))
            .collect_view();
        let map = (!spots.is_empty()).then(|| screen.places(spots.clone()));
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

/// The proof another team sent, if that's what the report is.
fn shared(report: &Report) -> Option<SharedProof> {
    (report.finding.get("kind")? == SHARED_PROOF)
        .then(|| serde_json::from_value(report.finding.clone()).ok())
        .flatten()
}

/// The report's card, held up with its answer drawn on it: after the play
/// that found it out, or from the Log drawer. Belongs inside the table's
/// catalog.
#[component]
pub fn RevealedCard(
    revealed: RwSignal<Option<Report>>,
    #[prop(into)] now: Signal<i64>,
) -> impl IntoView {
    let catalog = expect_context::<StoredValue<CardCatalog>>();
    let screen = StoredValue::new(Screen::get());
    move || {
        let report = revealed.get()?;
        let front = RwSignal::new(false);
        let at = report.created_at;
        let title = report.title.clone();
        // A card the catalog can't draw, or that has gone, leaves its answer on
        // a blank one.
        let face = report.face.clone().filter(|face| catalog.with_value(|c| c.draws(face)));
        let has_front = face.is_some();
        let content = ViewFn::from(move || match shared(&report) {
            Some(proof) => {
                let proofs = vec![ReturnedProof { team: String::new(), proof }];
                view! { <Proofs proofs=proofs summary=report.summary.clone() /> }.into_any()
            }
            None => screen.with_value(|s| s.finding(&report)),
        });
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
    revealed: RwSignal<Option<Report>>,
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
                                    on:click=move |_| revealed.set(Some(report.clone()))>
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
