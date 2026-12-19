//! A single tabletop with local samples. No team, ledger or live game actions.
//! The table itself is the shared `card_table`; the lab only supplies its data,
//! the card buttons and the test controls.
use card_studio::{
    card_table::{format_duration, CardCatalog, CatalogFonts, HandTable},
    schema::{CardKind, LoadedPack},
};
use leptos::prelude::*;

use crate::{
    lab_samples,
    state::{Held, Lab, Sample::*, CITY},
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
    let catalog = StoredValue::new(CardCatalog::from_pack(&pack, Some(ASSETS.into())));
    provide_context(catalog);
    let lab = Lab::new(pack);
    let state = Memo::new(move |_| lab.table());
    let ready = RwSignal::new(false);
    Effect::new(move |_| ready.set(true));
    let speed = RwSignal::new("2.5".to_string());
    provide_context(speed);
    let card_actions = Callback::new(move |id| match lab.held(id) {
        Some(item) => view! { <CardAction lab=lab item=item /> }.into_any(),
        None => ().into_any(),
    });
    let inspector_extra = move || {
        view! {
            <Show when=move || lab.pending.get()>
                <button class="pending-curse" on:click=move |_| lab.close()>"ϟ View incoming curse"</button>
            </Show>
            <Tools lab=lab inspecting=true />
        }
    };
    view! {
        <div class="card-lab" data-ready=move || ready.get().to_string() style=move || format!("--card-tempo: {}", speed.get())>
            <CatalogFonts />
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
            <HandTable balance=Signal::derive(move || Some(lab.balance.get())) state=state actions=lab.actions() selection=lab.selected
                error=lab.error paused=Signal::derive(move || lab.paused.get().is_some())
                now=Signal::derive(move || lab.now()) card_actions=card_actions
                inspector_extra=inspector_extra on_close=Callback::new(move |()| lab.after_close())
                initial=1 />
        </div>
    }
}
