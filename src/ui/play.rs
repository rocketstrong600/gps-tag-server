//! Playing curses and power-ups from the player's table. A swiped card that
//! needs choices holds up over the [`PlayTray`]; a card in play gets its
//! actions as inspector buttons ([`InPlayButtons`]); what the team learns
//! is listed in the History drawer ([`TeamIntel`]).
use std::collections::BTreeMap;

use card_studio::{
    card_table::{ChannelState, InPlay, InstanceId, PlayRequest, PlayShape, PlayerCard, TableState},
    gps::Position,
    schema::{CardKind, PlayInputSpec, PlayInputType, TargetKind},
};
use leptos::prelude::*;

use crate::{
    api::{
        map::get_sectors,
        play::{clear_blocker, get_channel_statuses, get_team_intel, press_power_up, read_bearing},
    },
    models::Sector,
    ui::{
        error_text,
        events::{use_live_events, Feed},
        game_log::format_relative_age,
        hand::LiveTable,
        map::SectorMap,
    },
};

/// Another team in the game, as a card can be played on it.
#[derive(Clone, Debug, PartialEq)]
pub struct Rival {
    pub id: i64,
    pub name: String,
    pub hunted: bool,
}

/// The teams the player can choose to play a card on.
fn candidates(shape: &PlayShape, rivals: &[Rival]) -> Vec<Rival> {
    rivals
        .iter()
        .filter(|r| shape.target != TargetKind::Hunter || !r.hunted)
        .cloned()
        .collect()
}

/// The inputs a play asks for besides the team.
fn questions(shape: &PlayShape) -> Vec<PlayInputSpec> {
    shape
        .inputs
        .iter()
        .filter(|i| i.input_type != PlayInputType::TargetTeam)
        .cloned()
        .collect()
}

/// Whether a swiped card waits for choices before it flies.
pub fn asks_choices(card: &PlayerCard) -> bool {
    card.play
        .as_ref()
        .is_some_and(|shape| shape.chooses_team || !questions(shape).is_empty())
}

const COMPASS: [(&str, u16); 8] = [
    ("N", 0),
    ("NE", 45),
    ("E", 90),
    ("SE", 135),
    ("S", 180),
    ("SW", 225),
    ("W", 270),
    ("NW", 315),
];

/// What a swiped card is played on, asked under the raised card. With only
/// a team to choose, tapping a team plays it; otherwise Play sends the lot.
#[component]
pub fn PlayTray(
    id: InstanceId,
    card: PlayerCard,
    shape: PlayShape,
    state: Memo<TableState>,
    rivals: Signal<Vec<Rival>>,
    now: Signal<i64>,
    busy: Signal<bool>,
    on_play: Callback<PlayRequest>,
    on_cancel: Callback<()>,
) -> impl IntoView {
    let team = RwSignal::new(None::<i64>);
    let answers = RwSignal::new(BTreeMap::<String, String>::new());
    let picks_team = shape.chooses_team;
    let asked = questions(&shape);
    let direct = asked.is_empty();
    let team_key = shape
        .inputs
        .iter()
        .find(|i| i.input_type == PlayInputType::TargetTeam)
        .map(|i| i.key.clone());
    // Distances start in the middle of their range, so the slider has a value.
    for q in asked.iter().filter(|q| q.input_type == PlayInputType::Distance) {
        let (min, max) = (q.min.unwrap_or(50.), q.max.unwrap_or(1000.));
        let mid = ((min + max) / 2. / 10.).round() * 10.;
        answers.update(|a| {
            a.insert(q.key.clone(), format!("{mid:.0}"));
        });
    }
    let teams = Memo::new(move |_| rivals.with(|r| candidates(&shape, r)));
    // A curse needs its channel free on the team it lands on.
    let channel = card.channel.clone().filter(|_| card.kind == CardKind::Curse);
    let channels = LocalResource::new({
        let channel = channel.clone();
        move || {
            let teams = teams.get();
            let channel = channel.clone();
            async move {
                let mut states = BTreeMap::new();
                let Some(channel) = channel else {
                    return states;
                };
                for rival in teams {
                    if let Ok(list) = get_channel_statuses(rival.id).await {
                        if let Some(status) = list.into_iter().find(|s| s.key == channel) {
                            states.insert(rival.id, status.state);
                        }
                    }
                }
                states
            }
        }
    });
    let checks_channel = channel.is_some();
    let channel_state = move |team: i64| channels.get().and_then(|c| c.get(&team).cloned());
    let free = move |team: i64| match channel_state(team) {
        None | Some(ChannelState::Ready) => true,
        Some(ChannelState::Busy(until)) => until.is_some_and(|c| c.remaining(now.get()) == Some(0)),
        Some(ChannelState::CoolingDown(until)) => until.remaining(now.get()) == Some(0),
    };
    let request = {
        let team_key = team_key.clone();
        move || {
            let mut inputs = answers.get_untracked();
            let target = team.get_untracked();
            if let (Some(key), Some(target)) = (&team_key, target) {
                inputs.insert(key.clone(), target.to_string());
            }
            PlayRequest {
                instance_id: id,
                target_team_id: target,
                inputs,
                fix: None,
            }
        }
    };
    let complete = {
        let asked = asked.clone();
        move || {
            (!picks_team || team.get().is_some_and(free))
                && answers.with(|a| asked.iter().all(|q| a.get(&q.key).is_some_and(|v| !v.trim().is_empty())))
        }
    };
    let loose = Memo::new(move |_| {
        state.with(|s| {
            s.cards
                .iter()
                .filter(|c| {
                    c.face.card().kind == CardKind::Challenge
                        && c.status.seal.is_none()
                        && !s.is_claim_lock(c.instance_id)
                })
                .map(|c| (c.instance_id, c.face.card().title.clone()))
                .collect::<Vec<_>>()
        })
    });
    let heading = if picks_team {
        format!("Play {} on…", card.title)
    } else {
        format!("Play {}", card.title)
    };
    let team_name = move || {
        let chosen = team.get()?;
        teams.with(|t| t.iter().find(|r| r.id == chosen).map(|r| r.name.clone()))
    };
    let play = {
        let request = request.clone();
        move || on_play.run(request())
    };

    view! {
        <div class="play-tray" role="group" aria-label=heading.clone()>
            <p class="play-heading">{heading.clone()}</p>
            {picks_team.then(|| {
                let request = request.clone();
                view! {
                    <div class="play-teams" role="radiogroup" aria-label="Team">
                        {move || {
                            let request = request.clone();
                            teams.get().into_iter().map(move |rival| {
                                let request = request.clone();
                                let (rid, hunted) = (rival.id, rival.hunted);
                                let status = move || match channel_state(rid) {
                                    None if checks_channel && channels.get().is_none() => "Checking…".to_string(),
                                    None | Some(ChannelState::Ready) => if hunted { "Has The Box".into() } else { String::new() },
                                    Some(ChannelState::Busy(Some(until))) => format!("Busy · {}", until.text(now.get())),
                                    Some(ChannelState::Busy(None)) => "Busy".into(),
                                    Some(ChannelState::CoolingDown(until)) => format!("Cooling · {}", until.text(now.get())),
                                };
                                view! {
                                    <button type="button" role="radio" aria-checked=move || (team.get() == Some(rid)).to_string()
                                        disabled=move || busy.get() || !free(rid)
                                        on:click=move |_| {
                                            team.set(Some(rid));
                                            if direct {
                                                on_play.run(request());
                                            }
                                        }>
                                        <span>{rival.name.clone()}</span>
                                        <small>{status}</small>
                                    </button>
                                }
                            }).collect_view()
                        }}
                    </div>
                }
            })}
            {asked.into_iter().map(|q| view! { <Question question=q answers=answers loose=loose /> }).collect_view()}
            <div class="play-buttons">
                <button type="button" on:click=move |_| on_cancel.run(())>"Cancel"</button>
                {(!direct).then(|| view! {
                    <button type="button" class="play-go" disabled=move || busy.get() || !complete()
                        on:click=move |_| play()>
                        {move || match team_name() {
                            Some(name) => format!("Play on {name}"),
                            None => "Play".into(),
                        }}
                    </button>
                })}
            </div>
        </div>
    }
}

/// One of a card's play inputs.
#[component]
fn Question(
    question: PlayInputSpec,
    answers: RwSignal<BTreeMap<String, String>>,
    loose: Memo<Vec<(InstanceId, String)>>,
) -> impl IntoView {
    let value = {
        let key = question.key.clone();
        Memo::new(move |_| answers.with(|a| a.get(&key).cloned().unwrap_or_default()))
    };
    let set = {
        let key = question.key.clone();
        Callback::new(move |v: String| {
            answers.update(|a| {
                a.insert(key.clone(), v);
            })
        })
    };
    let label = question.label.clone();
    let body = match question.input_type {
        PlayInputType::Direction => view! {
            <div class="play-compass" role="radiogroup" aria-label=label.clone()>
                {COMPASS.map(|(point, deg)| {
                    let deg = deg.to_string();
                    let picked = {
                        let deg = deg.clone();
                        move || value.with(|v| *v == deg)
                    };
                    view! {
                        <button type="button" role="radio" aria-checked=move || picked().to_string()
                            on:click=move |_| set.run(deg.clone())>{point}</button>
                    }
                })}
            </div>
        }
        .into_any(),
        PlayInputType::Distance => {
            let (min, max) = (question.min.unwrap_or(50.), question.max.unwrap_or(1000.));
            view! {
                <input type="range" aria-label=label.clone() min=min max=max step="10"
                    prop:value=move || value.get()
                    aria-valuetext=move || format!("{} m", value.get())
                    on:input=move |ev| set.run(event_target_value(&ev)) />
            }
            .into_any()
        }
        PlayInputType::OwnHandCard => view! {
            <div class="play-teams" role="radiogroup" aria-label=label.clone()>
                {move || {
                    let list = loose.get();
                    if list.is_empty() {
                        return view! { <p class="play-empty">"You have no challenge you can pass on."</p> }.into_any();
                    }
                    list.into_iter().map(|(cid, title)| {
                        let picked = move || value.with(|v| *v == cid.to_string());
                        view! {
                            <button type="button" role="radio" aria-checked=move || picked().to_string()
                                on:click=move |_| set.run(cid.to_string())><span>{title}</span></button>
                        }
                    }).collect_view().into_any()
                }}
            </div>
        }
        .into_any(),
        PlayInputType::Text | PlayInputType::TargetTeam => view! {
            <input type="text" class="play-text" aria-label=label.clone() prop:value=move || value.get()
                on:input=move |ev| set.run(event_target_value(&ev)) />
        }
        .into_any(),
    };
    let unit = (question.input_type == PlayInputType::Distance).then_some(move || format!(" · {} m", value.get()));
    view! {
        <div class="play-question">
            <p class="play-label">{label}{unit}</p>
            {body}
        </div>
    }
}

/// The buttons on a card in play: read a bearing, take a reading, or pay
/// off a curse filling a slot. Each asks the server, and what it learned
/// goes to `note`.
#[component]
pub fn InPlayButtons(
    table: LiveTable<TableState>,
    id: InstanceId,
    in_play: InPlay,
    now: Signal<i64>,
    blocked: Signal<bool>,
    note: RwSignal<String>,
    /// The card whose Clear waits for a second tap.
    confirm: RwSignal<Option<InstanceId>>,
    /// What a change to the table announces.
    hand_events: Vec<crate::models::ServerEvent>,
) -> impl IntoView {
    let state = table.state();
    match in_play {
        InPlay::Bearing => view! {
            <button disabled=blocked on:click=move |_| {
                note.set("Finding your location…".into());
                table.run(
                    async move {
                        let fix = crate::ui::camera::locate().await.map_err(ServerFnError::new)?;
                        read_bearing(id, fix).await
                    },
                    move |text| {
                        note.set(text);
                        state.get_untracked()
                    },
                    Vec::new(),
                );
            }>"Read bearing"</button>
        }
        .into_any(),
        InPlay::Charges { used, total, next } => {
            let waiting = move || next.and_then(|c| c.remaining(now.get())).filter(|&s| s > 0);
            let spent = used >= total;
            let off = move || blocked.get() || spent || waiting().is_some();
            view! {
                <button disabled=off
                    on:click=move |_| {
                        let events = hand_events.clone();
                        note.set("Finding your location…".into());
                        table.run(
                            async move {
                                let fix = crate::ui::camera::locate().await.map_err(ServerFnError::new)?;
                                press_power_up(id, fix).await
                            },
                            move |outcome| {
                                note.set(outcome.message.unwrap_or_default());
                                outcome.table
                            },
                            events,
                        );
                    }>
                    {move || match waiting() {
                        Some(secs) => format!("Next reading in {}", card_studio::card_table::format_duration(secs)),
                        None if spent => "No readings left".into(),
                        None => format!("Take a reading · {} left", total - used),
                    }}
                </button>
            }
            .into_any()
        }
        InPlay::Blocker { cost } => {
            let confirming = move || confirm.get() == Some(id);
            view! {
                <button class:confirm=confirming disabled=blocked on:click=move |_| if confirming() {
                    confirm.set(None);
                    let events = hand_events.clone();
                    table.run(clear_blocker(id), move |outcome| {
                        note.set(outcome.message.unwrap_or_default());
                        outcome.table
                    }, events);
                } else {
                    confirm.set(Some(id));
                }>
                    {move || if confirming() { format!("Pay ${cost} to clear") } else { format!("Clear · ${cost}") }}
                </button>
            }
            .into_any()
        }
    }
}

/// What the team has learned from its cards, newest first: readings,
/// bearings, places, and proof other teams sent for cards the team played.
/// Only the team and the Gamemasters can see it.
#[component]
pub fn TeamIntel(game_id: i64, team_id: i64, #[prop(into)] now: Signal<i64>) -> impl IntoView {
    let live = use_live_events();
    let reports = LocalResource::new(move || {
        live.version(Feed::Intel { game_id, team_id });
        get_team_intel()
    });
    // The report on the map, if one is open: an Echo answer or a location.
    let mapped = RwSignal::new(None::<i64>);
    move || {
        reports.get().map(|result| match result {
            Err(e) => view! { <p class="alert-error">{error_text(&e)}</p> }.into_any(),
            Ok(list) if list.is_empty() => ().into_any(),
            Ok(list) => {
                let places: Vec<(i64, Vec<Sector>, Vec<Position>)> = list
                    .iter()
                    .filter(|r| r.kind == "sector" || r.fix.is_some())
                    .map(|r| (r.id, r.sectors.clone(), r.fix.into_iter().collect()))
                    .collect();
                let map = move || {
                    let id = mapped.get()?;
                    let (_, answer, spots) = places.iter().find(|(r, _, _)| *r == id)?.clone();
                    Some(view! { <IntelMap answer=answer spots=spots /> })
                };
                view! {
                    <section class="card space-y-3" aria-labelledby="team-intel">
                        <h2 id="team-intel" class="section-title">"Intel"</h2>
                        <div class="scroll-list log-list">
                            {list.into_iter().map(|report| {
                                let at = report.created_at;
                                let id = report.id;
                                let open = move || mapped.get() == Some(id);
                                let on_map = report.kind == "sector" || report.fix.is_some();
                                view! {
                                    <div class="flex items-start justify-between gap-3 rounded-lg border border-slate-800/70 bg-slate-950/50 px-3 py-2 text-xs">
                                        <div class="min-w-0 space-y-0.5">
                                            <span class="font-medium text-slate-100">{report.title}</span>
                                            <p class="meta-text">{report.summary}</p>
                                            {report.answer.map(|answer| view! {
                                                <p class="meta-text">"They answered: " <q>{answer}</q></p>
                                            })}
                                            {report.fix.map(|fix| view! {
                                                <p class="meta-text">{format!("Located to within {:.0} m.", fix.accuracy_m)}</p>
                                            })}
                                            {report.submission_id.filter(|_| report.has_media).map(|s| view! {
                                                <a class="intel-proof" href=format!("/api/media/{s}") target="_blank" rel="noopener">"See their proof"</a>
                                            })}
                                            {on_map.then(|| view! {
                                                <button
                                                    type="button"
                                                    class="intel-proof"
                                                    aria-expanded=move || open().to_string()
                                                    on:click=move |_| mapped.update(|m| *m = if *m == Some(id) { None } else { Some(id) })
                                                >
                                                    {move || if open() { "Hide the map" } else { "Show on map" }}
                                                </button>
                                            })}
                                        </div>
                                        <span class="shrink-0 font-mono text-[11px] tabular-nums text-slate-500">
                                            {move || format_relative_age(now.get(), at)}
                                        </span>
                                    </div>
                                }
                            }).collect_view()}
                        </div>
                        {map}
                    </section>
                }
                .into_any()
            }
        })
    }
}

/// The game's sectors with an *Echo* answer picked out, or where a team
/// sent its proof from.
#[component]
fn IntelMap(answer: Vec<Sector>, spots: Vec<Position>) -> impl IntoView {
    let current = LocalResource::new(get_sectors);
    let sectors = Signal::derive(move || current.get().and_then(Result::ok).unwrap_or_default());
    view! { <SectorMap sectors=sectors answer=answer spots=spots /> }
}
