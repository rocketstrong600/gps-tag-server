//! A single tabletop with local samples. No team, ledger or live game actions.
use card_studio::{
    card_motion::{CardAnchor, CardFan, CardInspection, CardSlot},
    card_view::{interpolate_vars, resolve_asset_url, CardView, PackFontsStyle},
    schema::{CardDef, CardKind, LoadedPack},
};
use leptos::prelude::*;
use std::collections::BTreeSet;

use crate::{
    lab_samples,
    state::{format_duration, Held, Lab, Sample, Sample::*, Selection, TimerKind, CITY, DEALS},
};

const ASSETS: &str = "/art/gps-tag-art/assets";
pub(crate) const LIMIT: usize = 5;

#[component]
pub fn CardLabPage() -> impl IntoView {
    let samples = Resource::new(|| (), |_| lab_samples());
    view! {
        <Suspense fallback=|| ()>
            {move || samples.get().map(|result| match result {
                Ok(pack) => view! { <CardLab pack=pack /> }.into_any(),
                Err(_) => "Could not load the card artwork samples.".into_any(),
            })}
        </Suspense>
    }
}

#[component]
fn Face(
    lab: Lab,
    sample: Sample,
    #[prop(optional)] item: Option<Held>,
    #[prop(default = None)] back: Option<Signal<bool>>,
) -> impl IntoView {
    // Only rebuild the Studio face if the text changes, never on clock ticks.
    let card =
        Memo::new(move |_| item.map_or_else(|| sample.card(lab), |held| held.visible_card(lab)));
    move || render_face(lab, sample, card.get(), back)
}

fn render_face(
    lab: Lab,
    sample: Sample,
    card: CardDef,
    back: Option<Signal<bool>>,
) -> impl IntoView {
    lab.pack.with_value(|pack| {
        let template = pack.manifest.templates[&card.template].clone();
        let channel = card
            .channel
            .as_ref()
            .and_then(|key| pack.manifest.effective_channels().remove(key));
        view! {
            <CardView pack_id=pack.manifest.pack.id.clone() card=card template=template
                fonts=pack.manifest.fonts.clone() channel=channel asset_base_url=Some(ASSETS.into())
                resolved_vars=sample.vars() show_back=back />
        }
    })
}

#[component]
fn LockIcon() -> impl IntoView {
    view! { <svg aria-hidden="true" width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4">
        <rect x="4" y="10" width="16" height="12" rx="3"/>
        <path d="M7 10V7a5 5 0 0 1 10 0v3"/>
    </svg> }
}

#[component]
fn Markers(lab: Lab, instance: usize, sample: Sample) -> impl IntoView {
    let timed = move || lab.timer(instance).is_some();
    let steps = sample.card(lab).checkpoints;
    let multi = !steps.is_empty();
    let mandatory = move || lab.progress.with(|p| p.mandatory == Some(instance));
    view! {
        {move || lab.timer(instance).map(|timer| {
            let label = match timer.kind {
                TimerKind::Assigned => "ϟ Not It",
                TimerKind::Accepted => "Due in",
                TimerKind::Effect if sample == SlowDown => "ϟ Active",
                TimerKind::Effect => "Active",
            };
            view! {
                <span class="active-seal" class:benefit=matches!(sample,Power(_)) class:deadline=timer.kind==TimerKind::Accepted>
                    {(timer.kind == TimerKind::Assigned).then(|| view! { <LockIcon /> })}
                    {label}" "<span role="timer">{move || format_duration(timer.end - lab.now())}</span>
                </span>
            }
        })}
        <span class="card-lock" hidden=move || timed() || (!multi && !mandatory()) aria-hidden="true">
            <Show when=mandatory>
                <LockIcon />
            </Show>
            {steps.into_iter().map(|step| {
                let done = Memo::new(move |_| lab.progress.with(|p| p.done(instance, &step.id)));
                view! { <span class:done=move || done.get()>{move || if done.get() { "✓" } else { "" }}</span> }
            }).collect_view()}
        </span>
    }.into_any()
}

#[component]
fn HandCard(lab: Lab, item: Held) -> impl IntoView {
    let instance = item.id;
    let anchor = CardAnchor::new();
    let sample = item.sample;
    let total = sample.card(lab).checkpoints.len();
    let label = Memo::new(move |_| {
        let card = item.visible_card(lab);
        format!(
            "{}. {} {}",
            card.title,
            interpolate_vars(&card.body, &sample.vars()),
            card.display_badge().unwrap_or_default()
        )
    });
    view! {
        <CardSlot anchor=anchor arrival=item.arrival>
            <div aria-hidden="true" class:active-curse={matches!(sample, SlowDown | Assigned)}>
                <Face lab=lab sample=sample item=item />
                <Markers lab=lab instance=instance sample=sample />
            </div>
            <button class="hand-pick" aria-label=move || lab.progress.with(|p| {
                let mut text = label.get();
                if let Some(timer) = p.timers.get(&instance) {
                    let label = match timer.kind {
                        TimerKind::Assigned => "Not It. Mandatory challenge",
                        TimerKind::Accepted => "Deadline",
                        TimerKind::Effect if sample == SlowDown => "Active curse",
                        TimerKind::Effect => "Active power-up",
                    };
                    text.push_str(&format!(". {label}. {} remaining", format_duration(timer.end - lab.now())));
                }
                if p.mandatory == Some(instance) { text.push_str(". Mandatory"); }
                if total > 0 {
                    let count = p.approved.get(&instance).map_or(0, BTreeSet::len);
                    text.push_str(&format!(". {count} of {total} checkpoints"));
                }
                text
            }) on:click=move |_| lab.open(Selection::Inspect(item, anchor))></button>
        </CardSlot>
    }
}

fn back_url(lab: Lab, template: &str) -> String {
    lab.pack.with_value(|p| {
        resolve_asset_url(
            &p.manifest.pack.id,
            &p.manifest.templates[template].back_image,
            Some(ASSETS),
        )
    })
}

#[component]
fn Pile(lab: Lab, #[prop(optional)] curse: bool) -> impl IntoView {
    let anchor = CardAnchor::new();
    let left = move || {
        if curse {
            lab.stock.get()
        } else {
            DEALS.len() - lab.drawn.get()
        }
    };
    let full = move || !curse && lab.challenges() >= LIMIT;
    let title = move || match (left(), full(), curse) {
        (0, _, _) => "Empty",
        (_, true, _) => "Full",
        (_, _, true) => "Curse",
        _ => "Draw",
    };
    let url = back_url(lab, if curse { "curse" } else { "challenge" });
    view! {
        <div class="pile" class:empty=move || { left() == 0 }>
            <div class="pile-art" node_ref=anchor id=if curse { "curse-stack" } else { "challenge-stack" }>
                <div aria-hidden="true" class="pile-edges">
                    {move || (1..left().min(5)).rev().map(|n| view! {
                        <i style=format!("--layer:{n}")></i>
                    }).collect_view()}
                </div>
                <img class="pile-back" src=url alt="" />
            </div>
            <button class="pile-action" disabled=move || { left() == 0 || full() || lab.paused.get().is_some() }
                aria-label=move || if curse { format!("{} · Mystery curse, {} left",title(),left()) }
                    else { format!("{} · {} of {LIMIT} challenges, {} left",title(),lab.challenges(),left()) }
                on:click=move |_| if curse { lab.open(Selection::Curse(anchor)) } else { lab.draw(1, false) }>
                <span>{title}</span>
                <span class="pile-value">{move || if curse { "$50+".into() } else { format!("{}/{LIMIT}",lab.challenges()) }}</span>
            </button>
        </div>
    }
}

#[component]
fn Table(lab: Lab) -> impl IntoView {
    let power = CardAnchor::new();
    let powers = lab.powers();
    view! {
        <section class="table-piles" aria-label="Decks and shop">
            <Pile lab=lab />
            <Pile lab=lab curse=true />
            <div class="pile market-pile">
                <div node_ref=power id="power-shop" aria-hidden="true">
                    {powers.into_iter().take(3).rev().map(|sample| view! { <Face lab=lab sample=sample /> }).collect_view()}
                </div>
                <button class="pile-action" aria-label="Shop for power-ups" on:click=move |_| lab.open(Selection::Power(power))>
                    <span>"Power-ups"</span>
                </button>
            </div>
        </section>
        <CardFan initial=1>
            <For each=move || lab.hand.get() key=|item| item.id
                children=move |item| view! { <HandCard lab=lab item=item /> } />
        </CardFan>
    }
}

// The lab follows the example spend curve. Only communicate bands to players.
fn odds(spend: i64) -> (&'static str, &'static str) {
    let shift = 1. - (-((spend - 50) as f64) / 100.).exp();
    let rarity = match (20. + 80. * shift) as u8 {
        0..=34 => "Common",
        35..=54 => "Uncommon",
        55..=74 => "Rare",
        _ => "Very rare",
    };
    let risk = match (8. + 62. * shift) as u8 {
        0..=14 => "Low",
        15..=34 => "Moderate",
        35..=49 => "High",
        _ => "Very high",
    };
    (rarity, risk)
}

#[component]
fn CursePurchase(lab: Lab) -> impl IntoView {
    view! {
        <div class="inspection-face mystery">
            <img class="pile-back" src=back_url(lab, "curse") alt="Curse deck" />
        </div>
        <div class="purchase wager">
            <div class="odds">
                <span>{move || odds(lab.spend.get()).0}</span>
                <span>{move || format!("{} backfire risk",odds(lab.spend.get()).1)}</span>
            </div>
            <input aria-label="Spend" type="range" min="50" max="200" step="5"
                aria-valuetext=move || format!("${}",lab.spend.get())
                prop:value=move || lab.spend.get().to_string()
                on:input=move |ev| {
                    lab.spend.set(event_target_value(&ev).parse().unwrap_or(50));
                    lab.error.set(String::new());
                } />
            <button disabled=move || lab.paused.get().is_some() on:click=move |_| lab.buy(Stranded, lab.spend.get_untracked())>
                {move || format!("Draw for ${}", lab.spend.get())}
            </button>
            <p role="alert">{move || lab.error.get()}</p>
        </div>
    }
}

#[component]
fn PowerShop(lab: Lab) -> impl IntoView {
    let chosen = RwSignal::new(None::<Sample>);
    let cancel = move || {
        chosen.set(None);
        lab.error.set(String::new());
    };
    view! {
        <div class="inspection-face power-market"
            data-disarm=move || chosen.get().is_some().then_some("")
            on:click=move |_| if chosen.get_untracked().is_some() { cancel(); }>
            <div class="market-browse">
                <CardFan label="Power-ups" locked=Some(Signal::derive(move || chosen.get().is_some()))>
                    {lab.powers().into_iter().map(|sample| {
                        let card = sample.card(lab);
                        let label = format!("Buy {}. {} {}",card.title,card.body,card.display_badge().unwrap_or_default());
                        let confirm = format!("Confirm purchase of {}",card.title);
                        let price = card.economy.unwrap().cost_cash.unwrap();
                        view! {
                            <CardSlot anchor=CardAnchor::new()>
                                <Face lab=lab sample=sample />
                                <button class="hand-pick" aria-label=label data-center-on-pick
                                    on:click=move |ev| {
                                        ev.stop_propagation();
                                        if chosen.get_untracked().is_some() { cancel(); }
                                        else { chosen.set(Some(sample)); }
                                    }></button>
                                <Show when=move || chosen.get() == Some(sample)>
                                    <p class="power-error" role="alert" on:click=|ev| ev.stop_propagation()>{move || lab.error.get()}</p>
                                    <div class="purchase confirm-power" role="group" aria-label=confirm.clone()
                                        on:click=|ev| ev.stop_propagation()>
                                        <button disabled=move || lab.paused.get().is_some()
                                            on:click=move |_| lab.buy(sample, price)>"Buy"</button>
                                    </div>
                                </Show>
                            </CardSlot>
                        }
                    }).collect_view()}
                </CardFan>
            </div>
        </div>
    }
}

#[component]
fn CardAction(lab: Lab, item: Held) -> impl IntoView {
    let sample = item.sample;
    let card = sample.card(lab);
    let paused = move || lab.paused.get().is_some();
    match card.kind {
        CardKind::Challenge if card.checkpoints.is_empty() => view! {
            <button disabled=paused on:click=move |_| {
                if item.awaiting_acceptance(lab) { lab.accept(item); }
                else { lab.approve(item,None); }
            }>{move || match sample {
                _ if item.awaiting_acceptance(lab) => "Accept",
                Gym => "Submit video",
                _ => "Submit photo",
            }}</button>
        }.into_any(),
        CardKind::Powerup => view! {
            <Show when=move || lab.timer(item.id).is_none()>
                <button disabled=paused on:click=move |_| lab.use_power(item)>"Use power-up"</button>
            </Show>
        }.into_any(),
        _ => ().into_any(),
    }
}

#[component]
fn Inspect(lab: Lab, selection: Selection) -> impl IntoView {
    let close = Callback::new(move |()| lab.close());
    let (item, origin) = match selection {
        Selection::Curse(origin) => return view! {
            <CardInspection label="Mystery curse".to_string() origin=Some(origin) on_close=close>
                <CursePurchase lab=lab />
            </CardInspection>
        }
        .into_any(),
        Selection::Power(origin) => {
            return view! {
                <CardInspection label="Power-ups".to_string() origin=Some(origin) on_close=close>
                    <PowerShop lab=lab />
                </CardInspection>
            }
            .into_any()
        }
        Selection::Inspect(item, origin) => (item, origin),
    };
    let sample = item.sample;
    let instance = item.id;
    let card = sample.card(lab);
    let back = RwSignal::new(false);
    let details = RwSignal::new(false);
    let toggle = move || {
        back.set(false);
        details.update(|v| *v = !*v);
    };
    let checkpoints = (!card.checkpoints.is_empty()).then_some(instance);
    view! {
        <CardInspection label=card.title origin=Some(origin) on_close=close>
            <div class="inspection-face" class:show-details=move || details.get()
                class:active-curse={matches!(sample, SlowDown | Assigned)}>
                <Face lab=lab sample=sample item=item back=Some(back.into()) />
                {checkpoints.map(|id| view! {
                    <div class="card-extra" inert=move || !details.get() aria-hidden=move || (!details.get()).to_string()>
                        <Show when=move || lab.progress.with(|p| p.mandatory == Some(id))>
                            <strong>"Finish to unlock claims"</strong>
                        </Show>
                        {card.checkpoints.into_iter().map(|step| {
                            let key = step.id.clone();
                            let done = Memo::new(move |_| lab.progress.with(|p| p.done(id, &step.id)));
                            view! {
                                <button class:complete=move || done.get() disabled=move || done.get() || lab.paused.get().is_some()
                                    on:click=move |_| lab.approve(item,Some(&key))>
                                    {move || if done.get() { "✓ " } else { "○ " }}{step.label}
                                </button>
                            }
                        }).collect_view()}
                    </div>
                    <button class="hand-pick" hidden=move || details.get() || back.get() aria-label="Checkpoints"
                        aria-pressed=move || details.get().to_string() on:click=move |_| toggle()></button>
                })}
                <Show when=move || !back.get()><Markers lab=lab instance=instance sample=sample /></Show>
            </div>
            <div class="inspect-actions">
                {checkpoints.map(|_| view! {
                    <button on:click=move |_| toggle()>
                        {move || if details.get() { "Front" } else { "Checkpoints" }}
                    </button>
                })}
                <Show when=move || !back.get()><CardAction lab=lab item=item /></Show>
                <button aria-pressed=move || back.get().to_string() on:click=move |_| {
                    details.set(false);
                    back.update(|v| *v = !*v);
                }>"Flip"</button>
            </div>
            <Show when=move || lab.pending.get()>
                <button class="pending-curse" on:click=move |_| lab.close()>"ϟ View incoming curse"</button>
            </Show>
            <Tools lab=lab inspecting=true />
        </CardInspection>
    }.into_any()
}

#[component]
fn Tools(lab: Lab, #[prop(optional)] inspecting: bool) -> impl IntoView {
    let panel = NodeRef::<leptos::html::Details>::new();
    let hide = move || {
        if let Some(el) = panel.get_untracked() {
            let _ = el.remove_attribute("open");
        }
    };
    let speed = expect_context::<RwSignal<String>>();
    view! {
        <details class="lab-controls" node_ref=panel>
            <summary aria-label="Test controls" title="Test controls">
                <svg width="22" height="22" viewBox="0 0 24 24" stroke="currentColor" stroke-width="1.8" fill="none" stroke-linecap="round" aria-hidden="true">
                    <path d="M3 7h4m5 0h9M3 17h9m5 0h4"/><circle cx="9.5" cy="7" r="2.5"/><circle cx="14.5" cy="17" r="2.5"/>
                </svg>
            </summary>
            <div class="lab-options">
                {(!inspecting).then(|| view! {
                    <select aria-label="Motion" prop:value=move || speed.get()
                        on:change=move |ev| speed.set(event_target_value(&ev))>
                        <option value="2.5">"Slow motion"</option><option value="1">"Normal motion"</option><option value="0">"No motion"</option>
                    </select>
                    <select aria-label="Purchase result" on:change=move |ev| lab.outcome.set(event_target_value(&ev))>
                        <option value="success">"Success"</option><option value="backfire">"Backfire"</option><option value="fail">"Decline"</option>
                    </select>
                    <button on:click=move |_| { hide(); lab.draw(2, false); }>"Deal pair"</button>
                    <button on:click=move |_| { hide(); lab.draw(1, true); }>"Grant reward"</button>
                    <button on:click=move |_| {
                        hide();
                        lab.reset();
                        request_animation_frame(move || lab.draw(2, false));
                    }>"Replay pair"</button>
                    <button on:click=move |_| { hide(); lab.reset(); }>"Reset"</button>
                    <button on:click=move |_| { hide(); lab.timed_challenge(); }>"Timed challenge"</button>
                    <button on:click=move |_| { hide(); lab.assign(); }>"Not It curse"</button>
                })}
                <button disabled=move || !lab.has_city() on:click=move |_| {
                    hide();
                    lab.progress.update(|p| {
                        let done = p.approved.entry(CITY).or_default();
                        if !done.remove("clock") { done.insert("clock".into()); }
                    });
                }>"Teammate update"</button>
                <button disabled=move || !lab.has_city() on:click=move |_| {
                    hide();
                    lab.progress.update(|p| p.mandatory = p.mandatory.is_none().then_some(CITY));
                }>"Toggle claim lock"</button>
                <button on:click=move |_| { hide(); lab.pause(); }>
                    {move || if lab.paused.get().is_some() { "Resume" } else { "Pause" }}
                </button>
                <button disabled=move || lab.paused.get().is_some() on:click=move |_| {
                    hide();
                    lab.clock.sync(lab.clock.seconds.get_untracked() + 60);
                }>"+1 minute"</button>
                <button on:click=move |_| { hide(); lab.receive(); }>"Incoming curse"</button>
            </div>
        </details>
    }
}

#[component]
fn CardLab(pack: LoadedPack) -> impl IntoView {
    let fonts = pack.manifest.fonts.clone();
    let id = pack.manifest.pack.id.clone();
    let lab = Lab::new(pack);
    let ready = RwSignal::new(false);
    Effect::new(move |_| ready.set(true));
    let speed = RwSignal::new("2.5".to_string());
    provide_context(speed);
    view! {
        <div class="card-lab" data-ready=move || ready.get().to_string() style=move || format!("--card-tempo: {}", speed.get())>
            <PackFontsStyle pack_id=id fonts=fonts asset_base_url=ASSETS.to_string() />
            <div class="lab-top">
                <strong class="wallet" aria-label=move || format!("Team cash ${}", lab.balance.get())>
                    <svg width="21" height="21" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" aria-hidden="true">
                        <ellipse cx="12" cy="7" rx="9" ry="4"/><path d="M3 7v5c0 5 18 5 18 0V7M3 12v5c0 5 18 5 18 0v-5"/>
                    </svg>
                    {move || format!("${}", lab.balance.get())}
                    <Show when=move || { lab.bonus.get() > 0 }>
                        <span class="time-bonus">{move || format!("+{}",format_duration(lab.bonus.get()))}</span>
                    </Show>
                </strong>
                <Show when=move || lab.paused.get().is_some()><span>"Paused"</span></Show>
                <Tools lab=lab />
            </div>
            <h1 class="sr-only">"Card lab"</h1>
            <div class="sr-only" role="status">{move || lab.notice.get()}</div>
            <div class="lab-results" role="status">{move || {
                let result = lab.result.get();
                (!result.is_empty()).then(|| view! { <span class="lab-toast">{result}</span> })
            }}</div>
            <Table lab=lab />
            {move || lab.selected.get().map(|selection| view! { <Inspect lab=lab selection=selection /> })}
        </div>
    }
}
