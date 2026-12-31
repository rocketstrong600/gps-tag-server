//! The Gamemaster's view of the teams' cards: one team's table at a time in the
//! players' own components, with approvals, grants and removals as its
//! actions, and the backfires in play, a tap from the card.
use flow::{
    events::{FlowEvent, LiveEvent},
    live::use_live_events,
    model::GameStatus,
    ui::{GmPage, LiveGame, Tab},
};
use leptos::prelude::*;
use leptos_router::{
    hooks::{use_location, use_navigate, use_query_map},
    NavigateOptions,
};
use proof::events::ProofEvent;
use ui_kit::{alert, error_note, error_text, ClientOnly};

use crate::{
    api::hand::{
        admin_acknowledge_card_notice, admin_approve_card, admin_card_notices, admin_get_team_table, admin_grant_card,
        admin_list_backfires, admin_list_game_cards, admin_remove_card, GmCardOutcome, GmTable,
    },
    card_table::{payout_text, CheckpointState, HandTable, InstanceId, TableActions, TableSelection, TableState},
    events::{CardEvent, CardFeed},
    hand::{CatalogScope, LiveTable},
    schema::{CardDef, VerifyChoiceSpec},
};

const TAB: &str = "cards";

/// The tab with each team's hand, on the Gamemaster's page for a game.
pub fn hands_tab() -> Tab<GmPage> {
    Tab::new(TAB, "Cards", |page: GmPage| page.live.map(|game| view! { <AdminHandsPanel game=game /> }).into_any())
}

/// The address of `team`'s hand, from the page at `path`.
pub fn hand_address(path: &str, team: i64) -> String {
    format!("{path}?tab={TAB}&team={team}")
}

#[component]
fn AdminHandsPanel(game: LiveGame) -> impl IntoView {
    let live = use_live_events();
    let game_id = game.id;
    // In a fixed order, not the scoreboard's, so the tabs and the default
    // team don't move under the Gamemaster as the scores change.
    let teams = Memo::new(move |_| {
        game.scores.with(|result| match result {
            Some(Ok(scores)) => {
                let mut teams = scores
                    .teams
                    .iter()
                    .map(|t| (t.team_id, t.team_name.clone()))
                    .collect::<Vec<_>>();
                teams.sort_unstable_by_key(|t| t.0);
                teams
            }
            _ => Vec::new(),
        })
    });
    let paused = Signal::derive(move || {
        game.scores.with(
            |result| !matches!(result, Some(Ok(scores)) if scores.status == GameStatus::Running),
        )
    });
    // The address keeps the team (`&team=`), so a team's sheet can open its
    // hand and a reload stays on it.
    let query = use_query_map();
    let path = use_location().pathname;
    let navigate = use_navigate();
    let choose = Callback::new(move |id: i64| {
        navigate(
            &hand_address(&path.get_untracked(), id),
            NavigateOptions { replace: true, scroll: false, ..Default::default() },
        );
    });
    let team = Memo::new(move |_| {
        let asked = query.with(|q| q.get("team").and_then(|t| t.parse::<i64>().ok()));
        teams.with(|t| {
            asked
                .filter(|id| t.iter().any(|t| t.0 == *id))
                .or_else(|| t.first().map(|t| t.0))
        })
    });
    // With many teams the tabs scroll sideways: keep the open one in sight.
    let tabs = NodeRef::<leptos::html::Div>::new();
    #[cfg(feature = "hydrate")]
    Effect::new(move |_| {
        use wasm_bindgen::JsCast;
        let (Some(id), Some(tabs)) = (team.get(), tabs.get()) else { return };
        let tab = document().get_element_by_id(&format!("team-tab-{id}"));
        if let Some(tab) = tab.and_then(|t| t.dyn_into::<web_sys::HtmlElement>().ok()) {
            tabs.set_scroll_left(tab.offset_left() - (tabs.client_width() - tab.offset_width()) / 2);
        }
    });
    let reveal = RwSignal::new(None::<InstanceId>);
    let name = move |id: i64| {
        teams.with(|t| {
            t.iter()
                .find(|t| t.0 == id)
                .map_or_else(|| format!("Team {id}"), |t| t.1.clone())
        })
    };
    // A backfire takes a card from the deck, so the decks feed announces it.
    let backfires = LocalResource::new(move || {
        live.version(CardFeed::Decks(game_id));
        admin_list_backfires(game_id)
    });

    view! {
        <section class="card space-y-4" aria-labelledby="team-hands">
            <h2 id="team-hands" class="section-title">"Team hands"</h2>
            <ClientOnly>
                <CardNotices game_id=game_id teams=teams />
                {move || backfires.get().and_then(Result::err).map(|e| error_note(&e))}
                {move || backfires.get().and_then(Result::ok).filter(|b| !b.is_empty()).map(|alerts| view! {
                    <ul class="space-y-2" aria-label="Backfires to enforce">
                        {alerts.into_iter().map(|alert| view! {
                            <li class="alert-warning flex items-center justify-between gap-3">
                                <span>{format!("ϟ Backfire on {}: {}", name(alert.team_id), alert.title)}</span>
                                <button type="button" class="btn-secondary shrink-0" on:click=move |_| {
                                    choose.run(alert.team_id);
                                    reveal.set(Some(alert.instance_id));
                                }>"Show"</button>
                            </li>
                        }).collect_view()}
                    </ul>
                })}
                <div role="tablist" aria-label="Teams" class="tab-bar" node_ref=tabs>
                    {move || teams.get().into_iter().map(|(id, team_name)| view! {
                        <button type="button" role="tab" id=format!("team-tab-{id}") aria-selected=move || (team.get() == Some(id)).to_string()
                            class=move || if team.get() == Some(id) { "tab-active" } else { "tab" }
                            on:click=move |_| choose.run(id)>{team_name}</button>
                    }).collect_view()}
                </div>
            </ClientOnly>
            <CatalogScope game_id=game_id>
                {move || team.get().map(|team_id| view! {
                    <TeamHand game_id=game_id team_id=team_id paused=paused now=game.now reveal=reveal />
                })}
            </CatalogScope>
        </section>
    }
}

#[component]
fn TeamHand(
    game_id: i64,
    team_id: i64,
    paused: Signal<bool>,
    #[prop(into)] now: Signal<i64>,
    reveal: RwSignal<Option<InstanceId>>,
) -> impl IntoView {
    let table = LiveTable::new(game_id, team_id, move || {
        admin_get_team_table(game_id, team_id)
    });
    let ready = move || table.view.with(Option::is_some);
    view! {
        <Show when=ready fallback=move || table.placeholder("Loading hand…")>
            <GmHand game_id=game_id team_id=team_id table=table paused=paused now=now reveal=reveal />
        </Show>
    }
}

/// A checkpoint or card waiting for the Gamemaster to say which option the
/// team completed.
#[derive(Clone)]
struct Approval {
    instance_id: InstanceId,
    checkpoint: Option<String>,
    card: CardDef,
    completes: bool,
    checkpoint_choice: Option<VerifyChoiceSpec>,
    card_choice: Option<VerifyChoiceSpec>,
}

#[component]
fn GmHand(
    game_id: i64,
    team_id: i64,
    table: LiveTable<GmTable>,
    paused: Signal<bool>,
    now: Signal<i64>,
    reveal: RwSignal<Option<InstanceId>>,
) -> impl IntoView {
    let state = table.state();
    let definitions = Memo::new(move |_| {
        table
            .view
            .with(|v| v.as_ref().map(|v| v.definitions.clone()))
            .unwrap_or_default()
    });
    let selection = RwSignal::new(None::<TableSelection>);
    let live = use_live_events();
    let approval = RwSignal::new(None::<Approval>);
    let confirm_remove = RwSignal::new(None::<InstanceId>);
    let blocked = Signal::derive(move || paused.get() || table.busy.get());
    let events = move || {
        vec![
            CardEvent::HandChanged { game_id, team_id }.into(),
            CardEvent::DecksChanged { game_id }.into(),
            FlowEvent::ScoresChanged { game_id }.into(),
            // Approving or removing a card cancels its queued attempts.
            ProofEvent::ReviewQueueChanged { game_id }.into(),
        ]
    };
    let report = move |outcome: GmCardOutcome| {
        if !outcome.shortfalls.is_empty() || !outcome.deferred.is_empty() {
            live.written(CardEvent::CardNoticesChanged { game_id });
        }
        outcome.table
    };
    let submit = move |approval: Approval, checkpoint_option, completion_option| {
        let request = admin_approve_card(
            game_id,
            team_id,
            approval.instance_id,
            approval.checkpoint,
            checkpoint_option,
            completion_option,
        );
        table.run(request, report, events());
    };
    // Review the exact payout before committing, even with no choices.
    let approve = move |instance_id: InstanceId, checkpoint: Option<String>| {
        let Some(card) = definitions.with(|d| d.get(&instance_id).cloned()) else {
            return;
        };
        let completes = finishes(
            &card,
            &state.get_untracked(),
            instance_id,
            checkpoint.as_deref(),
        );
        let pending = Approval {
            completes,
            checkpoint_choice: checkpoint.as_deref().and_then(|key| {
                let step = card.checkpoints.iter().find(|c| c.id == key)?;
                step.verify.choice.clone()
            }),
            card_choice: completes
                .then(|| card.verify.as_ref().and_then(|v| v.choice.clone()))
                .flatten(),
            card,
            instance_id,
            checkpoint,
        };
        approval.set(Some(pending));
    };
    let actions = TableActions {
        draw: None,
        buy_unseen: None,
        buy: None,
        checkpoint: Callback::new(move |(id, key)| approve(id, Some(key))),
        appeal: None,
        play: None,
        lock_in: None,
    };
    let card_actions = Callback::new(move |id: InstanceId| {
        // A card that's proved, or one played on the team that asks it for proof,
        // finishes with one approval when it has no checkpoints.
        let completable = state.with_untracked(|s| {
            s.card(id).is_some_and(|c| {
                let card = c.face.card();
                let prompt = c.status.seal.is_some()
                    && definitions.with_untracked(|d| d.get(&id).is_some_and(CardDef::asks_target_for_proof));
                card.checkpoints.is_empty() && (card.kind.is_proved() || prompt)
            })
        });
        // A standing card stays in every hand; one in play on the team can go.
        let removable = state.with_untracked(|s| {
            s.card(id).is_some_and(|c| !c.face.card().standing || c.status.seal.is_some())
        });
        let removing = move || confirm_remove.get() == Some(id);
        view! {
            {completable.then(|| view! {
                <button disabled=blocked on:click=move |_| approve(id, None)>"Mark complete"</button>
            })}
            {removable.then(|| view! {
                <button class:confirm=removing disabled=blocked on:click=move |_| if removing() {
                    confirm_remove.set(None);
                    table.run(admin_remove_card(game_id, team_id, id), report, events());
                } else {
                    confirm_remove.set(Some(id));
                }>{move || if removing() { "Confirm remove" } else { "Remove" }}</button>
            })}
        }
        .into_any()
    });
    let inspector_extra = move || {
        let open = move || match (selection.get(), approval.get()) {
            (Some(TableSelection::Card(id, _)), Some(pending)) if pending.instance_id == id => {
                Some(pending)
            }
            _ => None,
        };
        let notes = move || {
            let Some(TableSelection::Card(id, _)) = selection.get() else {
                return None;
            };
            definitions
                .with(|d| d.get(&id).map(gm_notes))
                .filter(|n| !n.is_empty())
        };
        view! {
            {move || open().map(|pending| view! {
                <ChoiceForm approval=pending blocked=blocked
                    on_submit=Callback::new(move |(pending, cp, card)| {
                        approval.set(None);
                        submit(pending, cp, card);
                    })
                    on_cancel=Callback::new(move |()| approval.set(None)) />
            })}
            {move || notes().map(|notes| view! {
                <ul class="gm-notes" aria-label="Gamemaster notes">
                    {notes.into_iter().map(|n| view! { <li>{n}</li> }).collect_view()}
                </ul>
            })}
            <p class="inspect-error" role="alert">{move || table.error.get()}</p>
        }
    };

    view! {
        <div class="space-y-3">
            <div class="gm-table">
                <HandTable gm=true state=state actions=actions selection=selection error=table.error
                    paused=blocked now=now baseline=table.baseline reveal=reveal
                    card_actions=card_actions inspector_extra=inspector_extra
                    on_close=Callback::new(move |()| {
                        approval.set(None);
                        confirm_remove.set(None);
                    }) />
            </div>
            <p class="alert-error" role="alert"
                hidden=move || selection.with(Option::is_some) || table.error.with(String::is_empty)>
                {move || table.error.get()}
            </p>
            <GrantPicker game_id=game_id team_id=team_id table=table blocked=blocked
                on_granted=Callback::new(report) events=Callback::new(move |()| events()) />
        </div>
    }
}

/// Whether approving `checkpoint` (or, with none, the card) finishes the card,
/// so the card's own choice applies too.
fn finishes(card: &CardDef, state: &TableState, id: InstanceId, checkpoint: Option<&str>) -> bool {
    let Some(held) = state.card(id) else {
        return false;
    };
    card.checkpoints.iter().all(|step| {
        Some(step.id.as_str()) == checkpoint
            || held.status.checkpoint(&step.id)
                == CheckpointState::Approved
    })
}

/// The card's private notes for the Gamemaster, card first, then each checkpoint's.
fn gm_notes(card: &CardDef) -> Vec<String> {
    let card_note = card.verify.as_ref().and_then(|v| v.gm_notes.clone());
    let steps = card.checkpoints.iter().filter_map(|step| {
        let note = step.verify.gm_notes.as_ref()?;
        Some(format!("{}: {note}", step.label))
    });
    card_note.into_iter().chain(steps).collect()
}

#[component]
fn CardNotices(game_id: i64, teams: Memo<Vec<(i64, String)>>) -> impl IntoView {
    let live = use_live_events();
    let error = RwSignal::new(String::new());
    let notices = LocalResource::new(move || {
        live.version(CardFeed::CardNotices(game_id));
        admin_card_notices(game_id)
    });
    let acknowledge = move |id| {
        leptos::task::spawn_local(async move {
            match admin_acknowledge_card_notice(game_id, id).await {
                Ok(()) => {
                    error.set(String::new());
                    notices.refetch();
                }
                Err(e) => error.set(error_text(&e)),
            }
        });
    };
    view! {
        {move || notices.get().map(|result| match result {
            Ok(list) => list.into_iter().map(|notice| {
                let name = teams.with(|t| t.iter().find(|t| t.0 == notice.team_id)
                    .map_or_else(|| format!("Team {}", notice.team_id), |t| t.1.clone()));
                view! {
                    <div class="alert-warning flex flex-wrap items-center justify-between gap-2">
                        <span>{format!("{name} · {} — {}", notice.reason, notice.message)}</span>
                        <button type="button" class="btn-secondary" on:click=move |_| acknowledge(notice.id)>"Acknowledge"</button>
                    </div>
                }
            }).collect_view().into_any(),
            Err(e) => error_note(&e),
        })}
        <p role="alert" hidden=move || error.with(String::is_empty)>{move || error.get()}</p>
    }
}

/// Asks which option the team completed for each choice the approval needs.
#[component]
fn ChoiceForm(
    approval: Approval,
    blocked: Signal<bool>,
    on_submit: Callback<(Approval, Option<String>, Option<String>)>,
    on_cancel: Callback<()>,
) -> impl IntoView {
    let checkpoint = RwSignal::new(None::<String>);
    let card = RwSignal::new(None::<String>);
    let ready = {
        let (needs_checkpoint, needs_card) = (
            approval.checkpoint_choice.is_some(),
            approval.card_choice.is_some(),
        );
        move || {
            (!needs_checkpoint || checkpoint.with(Option::is_some))
                && (!needs_card || card.with(Option::is_some))
        }
    };
    let question = |choice: Option<VerifyChoiceSpec>, chosen: RwSignal<Option<String>>| {
        choice.map(|choice| {
            view! {
                <label class="field-label">
                    {choice.prompt}
                    <select class="input" on:change=move |ev| {
                        let value = event_target_value(&ev);
                        chosen.set((!value.is_empty()).then_some(value));
                    }>
                        <option value="">"Choose…"</option>
                        {choice.options.into_iter().filter(|o| !o.reject).map(|option| view! {
                            <option value=option.id>{option.label}</option>
                        }).collect_view()}
                    </select>
                </label>
            }
        })
    };
    let pending = StoredValue::new(approval.clone());
    view! {
        <form class="choice-form space-y-2" on:submit=move |ev| {
            ev.prevent_default();
            on_submit.run((pending.get_value(), checkpoint.get_untracked(), card.get_untracked()));
        }>
            <strong>{move || pending.with_value(|a| {
                let mut lines = Vec::new();
                if let Some(key) = &a.checkpoint {
                    if let Some(step) = a.card.checkpoints.iter().find(|s| &s.id == key) {
                        lines.push(step.label.clone());
                    }
                    if let Ok(p) = a.card.checkpoint_payout(key, checkpoint.get().as_deref()) {
                        lines.push(payout_text(&p));
                    }
                }
                if a.completes {
                    lines.push(format!("Complete {}", a.card.title));
                    if let Ok(p) = a.card.completion_payout(card.get().as_deref()) {
                        lines.push(payout_text(&p));
                    }
                }
                lines.retain(|s| !s.is_empty());
                lines.join(" · ")
            })}</strong>
            {question(approval.checkpoint_choice, checkpoint)}
            {question(approval.card_choice, card)}
            <div class="flex gap-2">
                <button type="submit" class="btn-primary" disabled=move || blocked.get() || !ready()>"Approve"</button>
                <button type="button" class="btn-ghost" on:click=move |_| on_cancel.run(())>"Cancel"</button>
            </div>
        </form>
    }
}

/// Gives the team any card in the game's snapshot, even past its hand limit.
#[component]
fn GrantPicker(
    game_id: i64,
    team_id: i64,
    table: LiveTable<GmTable>,
    blocked: Signal<bool>,
    on_granted: Callback<GmCardOutcome, GmTable>,
    events: Callback<(), Vec<LiveEvent>>,
) -> impl IntoView {
    let live = use_live_events();
    let cards = LocalResource::new(move || {
        live.version(CardFeed::Decks(game_id));
        admin_list_game_cards(game_id)
    });
    let search = RwSignal::new(String::new());
    // Memos, so a card leaving the deck doesn't reset the search or the list's
    // place.
    let failed = Memo::new(move |_| cards.with(|c| c.as_ref().and_then(|c| c.as_ref().err().map(error_text))));
    let found = Memo::new(move |_| {
        let search = search.get().trim().to_lowercase();
        let mut found = cards
            .with(|c| c.as_ref().and_then(|c| c.as_ref().ok()).cloned())
            .unwrap_or_default();
        found.retain(|c| {
            [c.card.title.as_str(), &c.pack_id, c.card.kind.name.as_str()]
                .iter()
                .any(|text| text.to_lowercase().contains(&search))
        });
        found.sort_by(|a, b| a.card.title.cmp(&b.card.title));
        found
    });
    let grant = move |game_card_id: i64| {
        let request = admin_grant_card(game_id, team_id, game_card_id);
        table.run(request, move |o| on_granted.run(o), events.run(()));
    };
    view! {
        <details class="card-subtle">
            <summary class="disclosure">"Grant a card"</summary>
            <div class="mt-3 space-y-3">
                <input type="search" class="input" aria-label="Search the cards" placeholder="Search by name, kind or pack"
                    bind:value=search />
                {move || failed.get().map(alert)}
                <Show when=move || failed.with(Option::is_none) && found.with(Vec::is_empty)>
                    <p class="empty-state">"No card matches."</p>
                </Show>
                <ul class="scroll-list" aria-label="Cards to grant" hidden=move || found.with(Vec::is_empty)>
                    <For each=move || found.get() key=|c| (c.game_card_id, c.available) let:card>
                        {
                            let id = card.game_card_id;
                            let kind = card.card.kind;
                            let left = match kind.runs_out() {
                                true => format!("{} · {} left", kind.name, card.available),
                                false => kind.name.clone(),
                            };
                            let gone = kind.runs_out() && card.available == 0;
                            let label = format!("Grant {}", card.card.title);
                            view! {
                                <li class="panel-row py-2">
                                    <div class="min-w-0">
                                        <p class="font-medium text-slate-100">{card.card.title}</p>
                                        <p class="meta-text">{left}" · "{card.pack_id}</p>
                                    </div>
                                    <button type="button" class="btn-secondary shrink-0" aria-label=label
                                        disabled=move || blocked.get() || gone on:click=move |_| grant(id)>"Grant"</button>
                                </li>
                            }
                        }
                    </For>
                </ul>
            </div>
        </details>
    }
}
