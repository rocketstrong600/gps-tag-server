//! Playing curses and power-ups from the player's table. A swiped card that
//! needs choices holds up over the [`PlayTray`]; a card in play gets its
//! actions as inspector buttons ([`InPlayButtons`]); what the team learns
//! is drawn on the card ([`intel`](crate::ui::intel)).
use std::collections::BTreeMap;

use card_studio::{
    card_type::one_of,
    card_table::{HandOver, InPlay, InstanceId, PlayRequest, PlayShape, PlayerCard, TableState},
    schema::{PlayInputSpec, PlayInputType, Role, TargetKind},
};
use leptos::prelude::*;

use crate::{
    api::play::{clear_blocker, press_power_up},
    models::IntelReport,
    ui::{
        hand::LiveTable,
        intel::show_outcome,
    },
};

/// Another team in the game, as a card can be played on it.
#[derive(Clone, Debug, PartialEq)]
pub struct Rival {
    pub id: i64,
    pub name: String,
    pub role: Role,
}

/// The teams the player can choose to play a card on.
fn candidates(shape: &PlayShape, rivals: &[Rival]) -> Vec<Rival> {
    rivals
        .iter()
        .filter(|r| match shape.target {
            TargetKind::Role(role) if !role.is_holder() => r.role == role,
            _ => true,
        })
        .cloned()
        .collect()
}

/// The inputs a play asks for in the tray, besides the team. A card from the
/// hand is swiped up instead.
fn questions(shape: &PlayShape) -> Vec<PlayInputSpec> {
    shape
        .inputs
        .iter()
        .filter(|i| !matches!(i.input_type, PlayInputType::TargetTeam | PlayInputType::OwnHandCard))
        .cloned()
        .collect()
}

/// Whether a swiped card waits for choices before it flies.
pub fn asks_choices(card: &PlayerCard) -> bool {
    card.play
        .as_ref()
        .is_some_and(|shape| shape.chooses_team || shape.hands_over() || !questions(shape).is_empty())
}

/// The numbers a direction or distance input can take, and how the tray
/// steps through them. The server refuses anything outside the card's own
/// `min` and `max`.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Range {
    min: f64,
    max: f64,
    step: f64,
}

impl Range {
    fn of(q: &PlayInputSpec) -> Option<Self> {
        match q.input_type {
            PlayInputType::Direction => Some(Self {
                min: q.min.unwrap_or(0.).max(0.),
                max: q.max.unwrap_or(359.).min(359.),
                step: 1.,
            }),
            PlayInputType::Distance => {
                let min = q.min.unwrap_or(50.).max(0.);
                let max = q.max.unwrap_or(1000.).max(min);
                // Ten metres at a time along a long slider, one along a short.
                let step = if max - min >= 100. { 10. } else { 1. };
                Some(Self { min, max, step })
            }
            _ => None,
        }
    }

    /// Halfway along, on a step.
    fn middle(self) -> f64 {
        (self.min + ((self.max - self.min) / 2. / self.step).round() * self.step).min(self.max)
    }

    /// The whole compass, so its eight points are enough to choose from.
    fn whole_circle(self) -> bool {
        self.min <= 0. && self.max >= 315.
    }

    fn holds(self, value: f64) -> bool {
        (self.min..=self.max).contains(&value)
    }
}

/// Whether `answer` will do for `q`.
fn answered(q: &PlayInputSpec, answer: Option<&String>) -> bool {
    let Some(answer) = answer.map(|a| a.trim()).filter(|a| !a.is_empty()) else {
        return false;
    };
    if q.input_type == PlayInputType::Location {
        return card_studio::gps::Position::parse_lat_lon(answer).is_some();
    }
    match Range::of(q) {
        Some(range) => answer.parse::<f64>().is_ok_and(|v| range.holds(v)),
        None => true,
    }
}

/// Arrow keys move through a group of radio buttons and pick one, as they
/// do through native radios.
fn radio_keys(ev: leptos::ev::KeyboardEvent) {
    #[cfg(feature = "hydrate")]
    {
        use wasm_bindgen::JsCast;
        let step = match ev.key().as_str() {
            "ArrowRight" | "ArrowDown" => 1,
            "ArrowLeft" | "ArrowUp" => -1,
            _ => return,
        };
        let Some(group) = ev.current_target().and_then(|t| t.dyn_into::<web_sys::Element>().ok()) else {
            return;
        };
        let Ok(list) = group.query_selector_all("[role=radio]:not(:disabled)") else { return };
        let buttons: Vec<web_sys::HtmlElement> =
            (0..list.length()).filter_map(|i| list.item(i)?.dyn_into().ok()).collect();
        if buttons.is_empty() {
            return;
        }
        let focused = web_sys::window().and_then(|w| w.document()).and_then(|d| d.active_element());
        let at = buttons
            .iter()
            .position(|b| focused.as_ref().is_some_and(|f| f == b.unchecked_ref::<web_sys::Element>()));
        let len = buttons.len() as i32;
        let next = at.map_or(0, |i| (i as i32 + step).rem_euclid(len) as usize);
        ev.prevent_default();
        let _ = buttons[next].focus();
        buttons[next].click();
    }
    #[cfg(not(feature = "hydrate"))]
    let _ = ev;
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
/// a team to choose, tapping a team plays it; otherwise Confirm sends the lot.
/// A play that hands over a card from the hand asks for that last, with the
/// cards themselves: swiping one up sends it.
#[component]
pub fn PlayTray(
    game_id: i64,
    id: InstanceId,
    card: PlayerCard,
    shape: PlayShape,
    state: Memo<TableState>,
    rivals: Signal<Vec<Rival>>,
    now: Signal<i64>,
    /// The game is paused or a request is out.
    busy: Signal<bool>,
    /// This play is on its way.
    sending: Signal<bool>,
    on_play: Callback<PlayRequest>,
    on_cancel: Callback<()>,
) -> impl IntoView {
    let team = RwSignal::new(None::<i64>);
    let answers = RwSignal::new(BTreeMap::<String, String>::new());
    let picks_team = shape.chooses_team;
    let hand_keys: Vec<String> = shape
        .inputs
        .iter()
        .filter(|i| i.input_type == PlayInputType::OwnHandCard)
        .map(|i| i.key.clone())
        .collect();
    let hands_over = !hand_keys.is_empty();
    let asked = questions(&shape);
    let direct = asked.is_empty();
    let team_key = shape
        .inputs
        .iter()
        .find(|i| i.input_type == PlayInputType::TargetTeam)
        .map(|i| i.key.clone());
    // Numbers start in the middle of what the card allows, so the slider has
    // a value; a direction across the whole compass waits for a point.
    for q in &asked {
        let start = Range::of(q).filter(|r| q.input_type == PlayInputType::Distance || !r.whole_circle());
        if let Some(range) = start {
            answers.update(|a| {
                a.insert(q.key.clone(), range.middle().to_string());
            });
        }
    }
    let teams = Memo::new(move |_| rivals.with(|r| candidates(&shape, r)));
    // A team whose channel is full or cooling down has to wait its turn.
    let wait = move |team: i64| state.with(|s| s.card(id)?.status.team_wait(team, now.get()));
    let free = move |team: i64| wait(team).is_none();
    // Preselect a sole candidate rival whenever the play still needs another
    // choice (extra inputs or handing over a card). When multiple rivals exist
    // and one is busy, keep the tray visible so the player sees why it waits.
    let only = Memo::new(move |_| {
        teams.with(|t| match t.as_slice() {
            [one] if picks_team && (hands_over || !direct) => Some(one.id),
            _ => None,
        })
    });
    let target = move || team.get().or_else(|| only.get());
    let request = {
        let team_key = team_key.clone();
        move || {
            let mut inputs = answers.get_untracked();
            let target = untrack(target);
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
            (!picks_team || target().is_some_and(free)) && answers.with(|a| asked.iter().all(|q| answered(q, a.get(&q.key))))
        }
    };
    // The questions in the tray are done, and what's left is the card to hand
    // over. If the team it's going to has to wait after all, the tray is back.
    let confirmed = RwSignal::new(direct);
    let handing = Memo::new({
        let complete = complete.clone();
        move |_| hands_over && confirmed.get() && complete()
    });
    let heading = if picks_team {
        format!("Play {} on…", card.title)
    } else {
        format!("Play {}", card.title)
    };
    let team_name = move || {
        let chosen = target()?;
        teams.with(|t| t.iter().find(|r| r.id == chosen).map(|r| r.name.clone()))
    };
    let play = {
        let request = request.clone();
        move || match hands_over {
            true => confirmed.set(true),
            false => on_play.run(request()),
        }
    };
    let title = card.title.clone();
    let hand_over = Callback::new({
        let request = request.clone();
        move |given: InstanceId| {
            let mut req = request();
            req.inputs.extend(hand_keys.iter().map(|key| (key.clone(), given.to_string())));
            on_play.run(req);
        }
    });
    let back = move || {
        if sending.get_untracked() {
            return;
        }
        if direct && (!picks_team || only.get_untracked().is_some()) {
            on_cancel.run(());
        } else {
            team.set(None);
            confirmed.set(direct);
        }
    };

    view! {
        <Show when=move || handing.get()>
            <PassOn title=title.clone() to=Signal::derive(team_name) state=state busy=busy sending=sending now=now
                on_send=hand_over on_back=Callback::new(move |()| back()) />
        </Show>
        <div class="play-tray" role="group" aria-label=heading hidden=move || handing.get()>
            {picks_team.then(|| view! { <p class="play-heading">"Play on…"</p> })}
            {picks_team.then(|| {
                let request = request.clone();
                // Tapping a team plays the card when it asks nothing else, so
                // those are buttons, not a choice to move through.
                view! {
                    <div class="play-teams" role=if direct { "group" } else { "radiogroup" } aria-label="Team"
                        on:keydown=move |ev| if !direct { radio_keys(ev) }>
                        {move || {
                            let request = request.clone();
                            teams.get().into_iter().map(move |rival| {
                                let request = request.clone();
                                let (rid, role) = (rival.id, rival.role);
                                let status = move || match wait(rid) {
                                    Some(wait) => wait.text(now.get()),
                                    None => if role.is_holder() { format!("Has {}", role.thing()) } else { String::new() },
                                };
                                view! {
                                    <button type="button" class:waiting=move || !free(rid) role=(!direct).then_some("radio")
                                        aria-checked=move || (!direct).then(|| (target() == Some(rid)).to_string())
                                        disabled=move || busy.get() || !free(rid)
                                        on:click=move |_| {
                                            team.set(Some(rid));
                                            if direct && !hands_over {
                                                on_play.run(request());
                                            }
                                        }>
                                        <crate::ui::teams::TeamBubble team_id=rid />
                                        <span class="min-w-0 flex-1 wrap-anywhere">{rival.name.clone()}</span>
                                        <small>{status}</small>
                                    </button>
                                }
                            }).collect_view()
                        }}
                    </div>
                }
            })}
            {asked.iter().cloned().map(|q| {
                let is_location = q.input_type == PlayInputType::Location;
                let commit_label = is_location.then(|| {
                    let key = q.key.clone();
                    let others: Vec<PlayInputSpec> = asked.iter().filter(|o| o.key != key).cloned().collect();
                    let card_title = card.title.clone();
                    Signal::derive(move || {
                        if hands_over {
                            return None;
                        }
                        if picks_team && !target().is_some_and(free) {
                            return None;
                        }
                        if !answers.with(|a| others.iter().all(|o| answered(o, a.get(&o.key)))) {
                            return None;
                        }
                        Some(match team_name() {
                            Some(name) => format!("Play on {name}"),
                            None => format!("Play {card_title}"),
                        })
                    })
                });
                let on_commit = is_location.then(|| {
                    let key = q.key.clone();
                    let request = request.clone();
                    Callback::new(move |val: String| {
                        answers.update(|a| {
                            a.insert(key.clone(), val);
                        });
                        on_play.run(request());
                    })
                });
                view! {
                    <Question
                        game_id=game_id
                        question=q
                        answers=answers
                        commit_label=commit_label
                        on_commit=on_commit
                        busy=busy
                    />
                }
            }).collect_view()}
            <div class="play-buttons">
                <button type="button" data-back disabled=move || handing.get() || sending.get()
                    on:click=move |_| on_cancel.run(())>"Cancel"</button>
                {(!direct).then(|| view! {
                    <button type="button" class="play-go" disabled=move || busy.get() || !complete()
                        on:click=move |_| play()>
                        {move || match team_name() {
                            _ if hands_over => "Next".into(),
                            Some(name) => format!("Confirm · {name}"),
                            None => "Confirm".into(),
                        }}
                    </button>
                })}
            </div>
        </div>
    }
}

/// The last step of a play that hands a challenge over: the team's own, in a
/// fan where the played card was. Escape, the back gesture and a tap beside
/// the cards go back a step, as the arrow does.
#[component]
fn PassOn(
    /// The card being played.
    title: String,
    /// The team it's going to.
    to: Signal<Option<String>>,
    state: Memo<TableState>,
    busy: Signal<bool>,
    sending: Signal<bool>,
    now: Signal<i64>,
    on_send: Callback<InstanceId>,
    on_back: Callback<()>,
) -> impl IntoView {
    let root = NodeRef::<leptos::html::Div>::new();
    // The swipe that led here left its button disabled, and focus nowhere.
    Effect::new(move |_| {
        if let Some(el) = root.get() {
            let _ = el.focus();
        }
    });
    // One is thrown while its request is out, so the fan keeps still.
    let cards = Memo::new(move |before: Option<&Vec<InstanceId>>| match (sending.get(), before) {
        (true, Some(before)) => before.clone(),
        _ => state.with(TableState::passable),
    });
    let blocked = Signal::derive(move || (busy.get() && !sending.get()).then(|| "Paused".to_string()));
    let named = title.clone();
    let choose = format!("Choose a {} to pass on.", one_of(|t| t.can_pass));
    let label = move || match to.get() {
        Some(team) => format!("{named} on {team}. {choose}"),
        None => format!("{named}. {choose}"),
    };
    view! {
        <div class="pass-on" role="group" aria-label=label tabindex="-1" node_ref=root
            on:click=move |_| on_back.run(())>
            <p class="pass-on-head" on:click=|ev| ev.stop_propagation()>
                <button type="button" aria-label="Back" data-back disabled=sending on:click=move |_| on_back.run(())>"‹"</button>
                <span>{title}</span>
                {move || to.get().map(|team| view! { <span aria-hidden="true">"→"</span><b>{team}</b> })}
            </p>
            <HandOver state=state cards=cards blocked=blocked sending=sending now=now on_send=on_send />
        </div>
    }
}

/// One of a card's play inputs.
#[component]
fn Question(
    game_id: i64,
    question: PlayInputSpec,
    answers: RwSignal<BTreeMap<String, String>>,
    commit_label: Option<Signal<Option<String>>>,
    on_commit: Option<Callback<String>>,
    busy: Signal<bool>,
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
    let is_location = question.input_type == PlayInputType::Location;
    let range = Range::of(&question);
    // Exact numbers, within what the card allows.
    let exact = move |range: Range, name: String, unit: &'static str| {
        view! {
            <label class="play-exact">
                <input type="number" class="play-text" inputmode="numeric" aria-label=name
                    min=range.min max=range.max step="1"
                    prop:value=move || value.get()
                    on:input=move |ev| set.run(event_target_value(&ev)) />
                <span aria-hidden="true">{unit}</span>
            </label>
        }
    };
    let body = match (question.input_type, range) {
        (PlayInputType::Direction, Some(range)) => {
            let points: Vec<(&str, u16)> = COMPASS.into_iter().filter(|&(_, deg)| range.holds(f64::from(deg))).collect();
            view! {
                {(!points.is_empty()).then(|| view! {
                    <div class="play-compass" role="radiogroup" aria-label=label.clone() on:keydown=radio_keys>
                        {points.into_iter().map(|(point, deg)| {
                            let deg = deg.to_string();
                            let picked = {
                                let deg = deg.clone();
                                move || value.with(|v| *v == deg)
                            };
                            view! {
                                <button type="button" role="radio" aria-checked=move || picked().to_string()
                                    on:click=move |_| set.run(deg.clone())>{point}</button>
                            }
                        }).collect_view()}
                    </div>
                })}
                {(!range.whole_circle()).then(|| exact(range, format!("{label} in degrees"), "°"))}
            }
            .into_any()
        }
        (PlayInputType::Distance, Some(range)) => view! {
            <div class="play-distance">
                <input type="range" aria-label=label.clone() min=range.min max=range.max step=range.step
                    prop:value=move || value.get()
                    aria-valuetext=move || format!("{} m", value.get())
                    on:input=move |ev| set.run(event_target_value(&ev)) />
                {exact(range, format!("{label} in metres"), "m")}
            </div>
        }
        .into_any(),
        (PlayInputType::Location, _) => view! {
            <crate::ui::map::LocationPicker
                game_id=game_id
                label=label.clone()
                value=value
                on_pick=set
                commit_label=commit_label
                on_commit=on_commit
                busy=Some(busy)
            />
        }
        .into_any(),
        _ => view! {
            <input type="text" class="play-text" aria-label=label.clone() prop:value=move || value.get()
                on:input=move |ev| set.run(event_target_value(&ev)) />
        }
        .into_any(),
    };
    view! {
        <div class="play-question">
            {(!is_location).then(|| view! { <p class="play-label">{label}</p> })}
            {body}
        </div>
    }
}

/// The buttons on a card in play: take a reading, or pay off a curse filling
/// a slot. Each asks the server. What it learned shows on the card: the one in
/// play, or `revealed` once the card is spent.
#[component]
pub fn InPlayButtons(
    table: LiveTable<TableState>,
    id: InstanceId,
    in_play: InPlay,
    now: Signal<i64>,
    blocked: Signal<bool>,
    note: RwSignal<String>,
    revealed: RwSignal<Option<IntelReport>>,
    /// The card whose Clear waits for a second tap.
    confirm: RwSignal<Option<InstanceId>>,
    /// What a change to the table announces.
    hand_events: Vec<crate::models::ServerEvent>,
) -> impl IntoView {
    // What stops a card being played stops one in play being used.
    let state = table.state();
    let blocked_by = move || state.with(|s| s.supply(s.card(id)?.face.card().kind).blocked.clone());
    match in_play {
        // The compass on the card reads itself, and an answer is swiped away.
        InPlay::Bearing | InPlay::Returned { .. } => ().into_any(),
        InPlay::Charges { used, total, next, .. } => {
            let waiting = move || next.and_then(|c| c.remaining(now.get())).filter(|&s| s > 0);
            let spent = used >= total;
            let off = move || blocked.get() || blocked_by().is_some() || spent || waiting().is_some();
            view! {
                <button disabled=off
                    aria-label=move || (!off()).then(|| format!("Take a reading · {} left", total - used))
                    on:click=move |_| {
                        let events = hand_events.clone();
                        note.set("Finding your location…".into());
                        table.run(
                            async move {
                                let fix = crate::ui::camera::locate().await;
                                note.try_set(String::new());
                                press_power_up(id, fix.map_err(ServerFnError::new)?).await
                            },
                            move |outcome| show_outcome(outcome, id, note, revealed),
                            events,
                        );
                    }>
                    {move || match waiting() {
                        Some(secs) => format!("Next reading in {}", crate::duration::format_duration(secs)),
                        None if spent => "No readings left".into(),
                        None => match blocked_by() {
                            Some(by) => format!("{by} blocks readings"),
                            None => "Take a reading".into(),
                        },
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
                    table.run(clear_blocker(id), move |outcome| show_outcome(outcome, id, note, revealed), events);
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

#[cfg(test)]
mod tests {
    use super::*;

    fn input(input_type: PlayInputType, min: Option<f64>, max: Option<f64>) -> PlayInputSpec {
        PlayInputSpec {
            key: "k".into(),
            label: "K".into(),
            input_type,
            min,
            max,
        }
    }

    #[test]
    fn numbers_start_inside_the_card_s_range_on_a_step() {
        let distance = Range::of(&input(PlayInputType::Distance, None, None)).unwrap();
        assert_eq!((distance.step, distance.middle()), (10., 530.));
        let short = Range::of(&input(PlayInputType::Distance, Some(51.), Some(52.))).unwrap();
        assert_eq!(short.step, 1.);
        assert!(short.holds(short.middle()));
        let narrow = Range::of(&input(PlayInputType::Direction, Some(10.), Some(20.))).unwrap();
        assert!(!narrow.whole_circle());
        assert_eq!(narrow.middle(), 15.);
        assert!(COMPASS.iter().all(|&(_, deg)| !narrow.holds(f64::from(deg))));
        assert!(Range::of(&input(PlayInputType::Direction, None, None)).unwrap().whole_circle());
    }

    #[test]
    fn an_answer_outside_the_range_wont_do() {
        let q = input(PlayInputType::Distance, Some(51.), Some(52.));
        assert!(answered(&q, Some(&"52".to_string())));
        assert!(!answered(&q, Some(&"50".to_string())));
        assert!(!answered(&q, Some(&"far".to_string())));
        assert!(!answered(&q, None));
        assert!(answered(&input(PlayInputType::Text, None, None), Some(&"hi".to_string())));
    }
}
