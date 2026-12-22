//! What the team learns from its cards, drawn on the card that found it: a
//! card in play shows its readings while it's held up ([`InPlayReading`]), one
//! that answers at once comes back with its answer ([`RevealedCard`]), and the
//! Log drawer's Intel lists them all, each opening its card again
//! ([`TeamIntel`]).
use card_studio::{
    card_drawing::{CardDrawing, CompassDial, PlaceSign, RangeRing, Reading, Warmth, WarmthTrail},
    card_motion::CardInspection,
    card_table::{CardCatalog, CardFaceView, InPlay, InstanceId, TableState},
    card_view::BlankCard,
    gps::Position,
    schema::CaptureMode,
};
use leptos::prelude::*;

use crate::{
    api::{
        map::get_sectors,
        play::{get_team_intel, PlayOutcome},
    },
    duration::ago,
    models::{range_label, Finding, IntelReport, Sector, SharedProof},
    ui::{
        compass::DowsingCompass,
        error_note,
        events::{use_live_events, Feed},
        map::SectorMap,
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
        Trail,
    }
    let in_play = Memo::new(move |_| state.with(|s| s.card(id)?.status.in_play.clone()));
    // Built once for the kind of reading; the numbers change under it.
    let kind = Memo::new(move |_| {
        in_play.with(|p| match p {
            Some(InPlay::Bearing) => Some(Kind::Compass),
            Some(InPlay::Charges { .. }) => Some(Kind::Trail),
            Some(InPlay::Blocker { .. }) | None => None,
        })
    });
    move || match kind.get() {
        None => ().into_any(),
        Some(Kind::Compass) => view! { <DowsingCompass id=id paused=paused /> }.into_any(),
        Some(Kind::Trail) => {
            let trail = Memo::new(move |_| match in_play.get() {
                Some(InPlay::Charges { trail, .. }) => trail,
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
                <Trail trail=trail total=total said=Signal::derive(said)
                    hint="Move, then take another reading to hear if you're warmer." />
            }
            .into_any()
        }
    }
}

/// *Thermometer*'s readings, with the last one in a word.
#[component]
fn Trail(
    #[prop(into)] trail: Signal<Vec<Warmth>>,
    #[prop(into)] total: Signal<usize>,
    said: Signal<String>,
    /// What to do next, while the card is still in play.
    #[prop(optional)]
    hint: &'static str,
) -> impl IntoView {
    let headline = Memo::new(move |_| match trail.with(|t| t.last().copied()) {
        Some(Warmth::Than(t)) => t.label().to_string(),
        _ => String::new(),
    });
    let text = move || headline.with(|h| after(h, &said.get()));
    view! {
        <Reading headline=headline text=Signal::derive(text)
            art=move || view! { <WarmthTrail trail=trail total=total /> }
            extra=move || (!hint.is_empty()).then(|| view! { <p class="reading-hint">{hint}</p> }) />
    }
}

/// `summary` without the answer it starts with, when that's shown above it in
/// large type.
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
        Finding::Temperature { trail, total } => view! {
            <Trail trail=Signal::stored(trail) total=Signal::stored(usize::from(total)) said=Signal::stored(summary) />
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
        Finding::Sector { sectors, drawn } => view! {
            <Reading text=summary art=move || view! {
                <IntelMap game_id=game_id drawn=drawn.clone() answer=sectors.clone() spots=Vec::new() />
            } />
        }
        .into_any(),
        Finding::SharedEvidence(proof) => view! { <Proof game_id=game_id proof=proof summary=summary /> }.into_any(),
        Finding::Words => view! { <Reading text=summary /> }.into_any(),
    }
}

/// Proof another team sent: what they recorded, where they were, and what
/// they typed.
#[component]
fn Proof(game_id: i64, proof: SharedProof, summary: String) -> impl IntoView {
    let SharedProof { media, answer, fix } = proof;
    let text = match fix {
        Some(fix) => format!("{summary} Located to within {:.0} m.", fix.accuracy_m),
        None => summary,
    };
    let art = move || {
        let recorded = media.map(|(id, capture)| {
            let src = format!("/api/media/{id}");
            match capture {
                CaptureMode::Photo => view! {
                    <a class="reading-media" href=src.clone() target="_blank" rel="noopener" aria-label="See their photo full size">
                        <img src=src.clone() alt="Their photo" />
                    </a>
                }
                .into_any(),
                CaptureMode::Video => view! {
                    <video class="reading-media" src=src controls playsinline preload="metadata"></video>
                }
                .into_any(),
                _ => view! { <audio class="reading-media" src=src controls preload="metadata"></audio> }.into_any(),
            }
        });
        let map = fix.map(|fix| view! {
            <IntelMap game_id=game_id drawn=Vec::new() answer=Vec::new() spots=vec![fix] />
        });
        view! {
            {recorded}
            {map}
            {answer.clone().map(|answer| view! { <p class="reading-quote">"They answered: " <q>{answer}</q></p> })}
        }
    };
    view! { <Reading text=text art=art /> }
}

/// The sectors *Echo* looked at (`drawn`) with its answer picked out, or
/// the game's sectors now behind where a team sent its proof from.
#[component]
fn IntelMap(game_id: i64, drawn: Vec<Sector>, answer: Vec<Sector>, spots: Vec<Position>) -> impl IntoView {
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
        live.version(Feed::Intel { game_id, team_id });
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
    use super::after;

    #[test]
    fn the_answer_isnt_said_twice() {
        assert_eq!(after("Yes", "Yes: The Box is within 50 m of you."), "The Box is within 50 m of you.");
        assert_eq!(after("Hotter", "Hotter: reading 2 of 4. Based"), "Reading 2 of 4. Based");
        assert_eq!(after("", "Starting reading taken."), "Starting reading taken.");
        // A report from before the answer led with one.
        assert_eq!(after("Hotter", "Hotter (reading 2 of 4)."), "Hotter (reading 2 of 4).");
    }
}
