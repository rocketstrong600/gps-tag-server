//! The Gamemaster's review queue: each attempt with its evidence, what the
//! Decision Model answered against the limits it was given, and the private
//! notes on it, with Approve and Reject. Whoever asked for the proof says what
//! it asked for ([`Reviewed`]).
use std::sync::Arc;

use flow::{
    duration::ago,
    events::{FlowEvent, LiveEvent},
    gps::distance_m,
    live::use_live_events,
    model::GameStatus,
    ui::{LiveGame, TeamPhotos},
};
use leptos::prelude::*;
use ui_kit::{error_note, error_text, ClientOnly, Photo};

use crate::{
    api::admin_review_submission,
    decision::CheckOutcome,
    events::ProofEvent,
    model::{GmRuling, ReviewCheck, ReviewChoice, ReviewFix, ReviewItem},
    spec::CaptureMode,
};

/// An attempt in the queue, with what only its asker knows about it.
pub trait Reviewed: Clone + Send + Sync + 'static {
    fn attempt(&self) -> &ReviewItem;

    /// What the proof is for, and which part of that, when it has several.
    fn title(&self) -> String;
    fn step(&self) -> Option<String> {
        None
    }

    /// What the team was asked for, to go beside what it sent.
    fn asked(&self) -> Option<AnyView> {
        None
    }

    /// `list` inside anything [`asked`](Self::asked) needs around it.
    fn within(_game: i64, list: ChildrenFn) -> AnyView {
        list()
    }

    /// A badge for one of the teams, on its photo from before the start.
    fn mark(&self) -> Option<(i64, &'static str)> {
        None
    }

    /// What the team had to be near when that's something that moves.
    fn moving(&self) -> &'static str {
        "the target"
    }

    /// What a ruling changes on the page beside the queue and the scores.
    fn changes(&self, _game: i64) -> Vec<LiveEvent> {
        Vec::new()
    }
}

/// The attempts in `queue`, one open at a time.
#[component]
pub fn ReviewQueue<T: Reviewed>(
    game: LiveGame,
    /// Read again whenever [`ProofFeed::ReviewQueue`](crate::events::ProofFeed)
    /// changes.
    queue: LocalResource<Result<Vec<T>, ServerFnError>>,
    /// Told how many attempts wait, for a badge elsewhere on the page.
    #[prop(optional_no_strip)]
    waiting: Option<RwSignal<usize>>,
    /// Where the team was, on a map with the place it was asked to be. Without
    /// it, the distance is given in words only.
    #[prop(optional_no_strip)]
    map: Option<Callback<ReviewFix, AnyView>>,
) -> impl IntoView {
    let game_id = game.id;
    // Rulings wait for the game to run.
    let paused = Signal::derive(move || {
        game.scores.with(
            |result| !matches!(result, Some(Ok(scores)) if scores.status == GameStatus::Running),
        )
    });
    let items = move || queue.get().and_then(Result::ok).unwrap_or_default();
    // One attempt is open at a time: the one picked, or else the longest
    // waiting. Picking the open one closes it.
    let picked = RwSignal::new(Pick::First);
    let open = Memo::new(move |_| {
        queue.with(|q| {
            let items = q.as_ref()?.as_ref().ok()?;
            match picked.get() {
                Pick::Closed => None,
                Pick::Item(id) if items.iter().any(|item| item.attempt().id == id) => Some(id),
                _ => items.first().map(|item| item.attempt().id),
            }
        })
    });
    let count = move || queue.with(|q| q.as_ref().and_then(|r| r.as_ref().ok()).map_or(0, Vec::len));
    if let Some(waiting) = waiting {
        Effect::new(move |_| waiting.set(count()));
    }

    let list = move || {
        view! {
            {move || queue.get().map(|result| match result {
                Ok(items) if items.is_empty() => view! {
                    <p class="text-sm text-slate-400">"Nothing waiting for you."</p>
                }.into_any(),
                Ok(_) => ().into_any(),
                Err(e) => error_note(&e),
            })}
            // Mounted once and keyed, so a refresh keeps each entry's draft.
            <ul class="space-y-2.5" aria-label="Attempts to review" hidden=move || count() == 0>
                <For each=items key=|item| item.attempt().id let:item>
                    {
                        let id = item.attempt().id;
                        let is_open = Memo::new(move |_| open.get() == Some(id));
                        let toggle = move |()| picked.set(if is_open.get_untracked() { Pick::Closed } else { Pick::Item(id) });
                        view! {
                            <li>
                                <ReviewEntry game_id=game_id item=item map=map paused=paused now=game.now
                                    open=is_open on_toggle=toggle />
                            </li>
                        }
                    }
                </For>
            </ul>
        }
        .into_any()
    };

    view! {
        <section class="card space-y-4" aria-labelledby="review-queue">
            <h2 id="review-queue" class="section-title">
                "Review queue"
                <ClientOnly>
                    {move || (count() > 0).then(|| view! {
                        <span class="badge-cyan ml-2">{count()}</span>
                    })}
                </ClientOnly>
            </h2>
            {T::within(game_id, Arc::new(list))}
        </section>
    }
}

/// Which attempt the Gamemaster has open.
#[derive(Clone, Copy, PartialEq)]
enum Pick {
    First,
    Item(i64),
    Closed,
}

#[component]
fn ReviewEntry<T: Reviewed>(
    game_id: i64,
    item: T,
    map: Option<Callback<ReviewFix, AnyView>>,
    paused: Signal<bool>,
    now: RwSignal<i64>,
    open: Memo<bool>,
    #[prop(into)] on_toggle: Callback<()>,
) -> impl IntoView {
    let live = use_live_events();
    let attempt = item.attempt().clone();
    let (id, team_id, sent_at) = (attempt.id, attempt.team_id, attempt.sent_at);
    let busy = RwSignal::new(false);
    let error = RwSignal::new(String::new());
    let option = RwSignal::new(None::<String>);
    let reason = RwSignal::new(String::new());
    let needs_option = attempt.choice.is_some();
    let changes = StoredValue::new(item.changes(game_id));
    let rule = move |ruling: GmRuling| {
        busy.set(true);
        error.set(String::new());
        let changes = changes.get_value();
        leptos::task::spawn_local(async move {
            let result = admin_review_submission(game_id, id, ruling).await;
            // The queue's own event may already have removed this entry.
            busy.try_set(false);
            match result {
                // The server's events refresh the page. These stand in for them
                // while the live feed is down.
                Ok(()) => {
                    live.written(ProofEvent::ReviewQueueChanged { game_id });
                    live.written(FlowEvent::ScoresChanged { game_id });
                    changes.into_iter().for_each(|event| live.written(event));
                }
                Err(e) => {
                    error.try_set(error_text(&e));
                }
            }
        });
    };
    let blocked = move || paused.get() || busy.get();
    let (title, step) = (item.title(), item.step());
    let label = match &step {
        Some(step) => format!("{title} · {step}"),
        None => title.clone(),
    };
    let sender = attempt
        .player_name
        .clone()
        .map_or_else(|| attempt.team_name.clone(), |p| format!("{p} ({})", attempt.team_name));

    let rejecting = RwSignal::new(false);
    let has_details = !attempt.checks.is_empty() || attempt.choice.is_some() || attempt.gm_notes.is_some();
    let why_class = if attempt.appealed.is_some() { "badge-cyan" } else { "badge-amber" };
    // The photo or clip loads the first time the attempt opens. After that the
    // body only hides, so a half-written reason stays.
    let seen = Memo::new(move |seen| open.get() || seen == Some(&true));
    let (moving, mark) = (item.moving(), item.mark());

    view! {
        <article class="review-entry" aria-label=label>
            <h3>
                <button type="button" class="review-head" aria-expanded=move || open.get().to_string()
                    on:click=move |_| on_toggle.run(())>
                    <span class="min-w-0 flex-1">
                        <span class="review-title">{title}</span>
                        {step.map(|step| view! { <span class="review-step">{step}</span> })}
                    </span>
                    <span class="review-from">
                        <span>{sender}</span>
                        <span>{move || ago(now.get() - sent_at)}</span>
                    </span>
                </button>
            </h3>
            <Show when=move || seen.get()>
                <div class="review-body" hidden=move || !open.get()>
                    <div class="review-why">
                        <span class=why_class>{attempt.why.clone()}</span>
                        {attempt.appealed.clone().map(|reason| view! {
                            <p class="text-sm text-slate-300">"Rejected automatically: " {reason}</p>
                        })}
                    </div>
                    // What was asked for beside what the team sent, so the two read together.
                    <div class="review-pair">
                        {item.asked().map(|asked| view! { <div class="review-asked">{asked}</div> })}
                        <div class="review-proof">
                            <Evidence item=attempt.clone() map=map moving=moving open=open />
                            {matches!(attempt.capture, CaptureMode::Photo | CaptureMode::Video).then(|| view! {
                                <TeamPhotos team_id=team_id mark=mark />
                            })}
                        </div>
                    </div>
                    {has_details.then(|| view! {
                        <div class="review-details">
                            <Checks checks=attempt.checks.clone() />
                            {attempt.choice.clone().map(|choice| view! { <Choice choice=choice /> })}
                            {attempt.gm_notes.clone().map(|notes| view! {
                                <div class="space-y-1">
                                    <p class="field-label">"Your notes"</p>
                                    <ul class="gm-notes" aria-label="Gamemaster notes"><li>{notes}</li></ul>
                                </div>
                            })}
                        </div>
                    })}
                    <footer class="review-actions">
                        <div class="review-buttons" hidden=move || rejecting.get()>
                            {attempt.choice.clone().map(|choice| view! {
                                <label class="field-label grow">
                                    {choice.prompt}
                                    <select class="input" on:change=move |ev| {
                                        let value = event_target_value(&ev);
                                        option.set((!value.is_empty()).then_some(value));
                                    }>
                                        <option value="">"Choose…"</option>
                                        {choice.options.into_iter().filter(|o| !o.reject).map(|o| view! {
                                            <option value=o.id>{o.label}</option>
                                        }).collect_view()}
                                    </select>
                                </label>
                            })}
                            <button type="button" class="btn-primary"
                                disabled=move || blocked() || (needs_option && option.with(Option::is_none))
                                on:click=move |_| rule(GmRuling::Approve { option: option.get_untracked() })>
                                "Approve"
                            </button>
                            <button type="button" class="btn-danger-ghost" disabled=blocked
                                on:click=move |_| rejecting.set(true)>
                                "Reject…"
                            </button>
                        </div>
                        {move || rejecting.get().then(|| view! {
                            <form class="review-reject" on:submit=move |ev| {
                                ev.prevent_default();
                                rule(GmRuling::Reject { reason: reason.get_untracked() });
                            }>
                                <label class="field-label grow">
                                    "Reason for the team (optional)"
                                    <input type="text" class="input" maxlength="200"
                                        placeholder="The Gamemaster didn't accept this."
                                        bind:value=reason />
                                </label>
                                <div class="flex gap-2">
                                    <button type="submit" class="btn-danger" disabled=blocked>"Reject"</button>
                                    <button type="button" class="btn-ghost" on:click=move |_| rejecting.set(false)>"Cancel"</button>
                                </div>
                            </form>
                        })}
                        <p class="alert-error" role="alert" hidden=move || error.with(String::is_empty)>
                            {move || error.get()}
                        </p>
                    </footer>
                </div>
            </Show>
        </article>
    }
    // Erased, so the keyed list's type stays within the compiler's limits.
    .into_any()
}

/// The recording, answer or location the team sent.
#[component]
fn Evidence(
    item: ReviewItem,
    map: Option<Callback<ReviewFix, AnyView>>,
    moving: &'static str,
    open: Memo<bool>,
) -> impl IntoView {
    let src = format!("/api/media/{}", item.id);
    let media = item.mime_type.as_ref().map(|_| match item.capture {
        CaptureMode::Photo => {
            view! { <Photo src=src alt="The team's photo".to_string() class="review-photo" /> }.into_any()
        }
        CaptureMode::Video => {
            view! { <video class="review-media" src=src.clone() controls playsinline preload="metadata"></video> }
                .into_any()
        }
        _ => view! { <audio src=src.clone() controls preload="metadata"></audio> }.into_any(),
    });
    view! {
        {media}
        {item.label.map(|(prompt, label)| view! {
            <p class="text-sm"><span class="text-slate-400">{prompt} " "</span><strong>{label}</strong></p>
        })}
        {item.text.map(|text| view! {
            <p class="text-sm"><span class="text-slate-400">"Answer: "</span><strong>{text}</strong></p>
        })}
        {item.gps.map(|fix| view! { <Fix fix=fix map=map moving=moving open=open /> })}
    }
}

/// Where the team was, and how far from where it had to be.
#[component]
fn Fix(fix: ReviewFix, map: Option<Callback<ReviewFix, AnyView>>, moving: &'static str, open: Memo<bool>) -> impl IntoView {
    let ReviewFix { at, target, radius_m } = fix.clone();
    let says = match (target, radius_m) {
        (Some(target), Some(radius)) => {
            let away = distance_m(at, target);
            format!("They were {away:.0} m from the target, which allows {radius:.0} m.")
        }
        (None, Some(radius)) => format!("They had to be within {radius:.0} m of {moving}."),
        _ => "Where they were.".to_string(),
    };
    view! {
        // Phones allow few maps at once, so a closed attempt gives its up.
        {move || map.filter(|_| open.get()).map(|map| map.run(fix.clone()))}
        <p class="text-sm text-slate-300">
            {says} " "
            <span class="text-slate-400">{format!("Their phone was sure to ±{:.0} m.", at.accuracy_m)}</span>
        </p>
    }
}

/// Each question's probability of yes, drawn against the limits it needed.
#[component]
fn Checks(checks: Vec<ReviewCheck>) -> impl IntoView {
    (!checks.is_empty()).then(|| {
        view! {
            <table class="review-checks">
                <caption>"Decision model"</caption>
                <thead class="sr-only">
                    <tr><th scope="col">"Question"</th><th scope="col">"Yes"</th></tr>
                </thead>
                <tbody>
                    {checks.into_iter().map(|check| {
                        let (mark, tone) = match check.outcome {
                            Some(CheckOutcome::Pass) => ("Pass", "pass"),
                            Some(CheckOutcome::Fail) => ("Fail", "fail"),
                            Some(CheckOutcome::Unsure) => ("Unsure", "unsure"),
                            None => ("No answer", "none"),
                        };
                        let fail_below = 1.0 - check.fail_confidence;
                        let needs = format!(
                            "Pass at {} or more, fail at {} or less",
                            percent(check.pass_confidence),
                            percent(fail_below)
                        );
                        let question = if check.required {
                            check.question
                        } else {
                            format!("{} (optional)", check.question)
                        };
                        let at = |p: f32| format!("left: {:.1}%", p.clamp(0.0, 1.0) * 100.0);
                        view! {
                            <tr class=format!("check {tone}")>
                                <td>
                                    <span class="check-question">{question}</span>
                                    <span class="check-meter" title=needs.clone() aria-hidden="true">
                                        <span class="check-fill" style=format!("width: {:.1}%", check.p_yes.unwrap_or(0.0).clamp(0.0, 1.0) * 100.0)></span>
                                        <span class="check-limit" style=at(fail_below)></span>
                                        <span class="check-limit" style=at(check.pass_confidence)></span>
                                    </span>
                                    <span class="sr-only">{needs}</span>
                                </td>
                                <td class="check-result">{check.p_yes.map_or_else(String::new, percent)} " " {mark}</td>
                            </tr>
                        }
                    }).collect_view()}
                </tbody>
            </table>
        }
    })
}

/// The choice question's options, with the model's probability for each.
#[component]
fn Choice(choice: ReviewChoice) -> impl IntoView {
    let chosen = choice.chosen.clone();
    let summary = match &chosen {
        Some((_, confidence)) => format!(
            "picked with {} confidence (the threshold is {})",
            percent(*confidence),
            percent(choice.min_confidence)
        ),
        None => "No answer".to_string(),
    };
    view! {
        <div class="text-sm space-y-1">
            <p><span class="text-slate-400">{choice.prompt}</span> " · " {summary}</p>
            <ul class="review-options">
                {choice.options.into_iter().map(|o| {
                    let picked = chosen.as_ref().is_some_and(|(id, _)| *id == o.id);
                    let label = if o.reject { format!("{} (rejects)", o.label) } else { o.label };
                    view! {
                        <li class:font-semibold=picked>
                            {label} " " {o.probability.map_or_else(String::new, percent)}
                        </li>
                    }
                }).collect_view()}
            </ul>
        </div>
    }
}

/// To a tenth of a percent, so a value just under a limit doesn't read as on it.
fn percent(p: f32) -> String {
    let tenths = (p * 1000.0).round() / 10.0;
    if tenths.fract() == 0.0 {
        format!("{tenths:.0}%")
    } else {
        format!("{tenths:.1}%")
    }
}
