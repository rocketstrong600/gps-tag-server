//! The Gamemaster's review queue: each attempt with its evidence, what the
//! Decision Model answered against the card's limits, and the card's private
//! notes, with Approve and Reject. **Mark complete** on the team's hand stays
//! as the override.
use card_studio::{card_table::CardFaceView, decision::CheckOutcome, schema::CaptureMode};
use leptos::prelude::*;

use crate::{
    api::review::{
        admin_review_queue, admin_review_submission, GmRuling, ReviewCheck, ReviewChoice,
        ReviewFix, ReviewItem,
    },
    models::{GameStatus, ServerEvent},
    ui::{
        error_text,
        events::{use_live_events, Feed},
        hand::CatalogScope,
        live_game::LiveGame,
        ClientOnly,
    },
};

#[component]
pub fn AdminReviewPanel(
    game: LiveGame,
    /// Told how many attempts wait, for a badge elsewhere on the page.
    #[prop(optional)]
    waiting: Option<RwSignal<usize>>,
) -> impl IntoView {
    let live = use_live_events();
    let game_id = game.id;
    let queue = LocalResource::new(move || {
        live.version(Feed::ReviewQueue(game_id));
        admin_review_queue(game_id)
    });
    // Rulings, like every card change, wait for the game to run.
    let paused = Signal::derive(move || {
        game.scores.with(
            |result| !matches!(result, Some(Ok(scores)) if scores.status == GameStatus::Running),
        )
    });
    let items = move || queue.get().and_then(Result::ok).unwrap_or_default();
    let count = move || queue.with(|q| q.as_ref().and_then(|r| r.as_ref().ok()).map_or(0, Vec::len));
    if let Some(waiting) = waiting {
        Effect::new(move |_| waiting.set(count()));
    }

    view! {
        <section class="card space-y-4" aria-labelledby="review-queue">
            <div class="space-y-1">
                <p class="eyebrow">"Evidence"</p>
                <h2 id="review-queue" class="section-title">
                    "Review Queue"
                    <ClientOnly>
                        {move || (count() > 0).then(|| view! {
                            <span class="badge-cyan ml-2">{count()}</span>
                        })}
                    </ClientOnly>
                </h2>
            </div>
            <CatalogScope game_id=game_id>
                {move || queue.get().map(|result| match result {
                    Ok(items) if items.is_empty() => view! {
                        <p class="text-sm text-slate-400">"Nothing waiting for you."</p>
                    }.into_any(),
                    Ok(_) => ().into_any(),
                    Err(e) => view! { <p class="alert-error">{error_text(&e)}</p> }.into_any(),
                })}
                // Mounted once and keyed, so a refresh keeps each entry's draft.
                <ul class="space-y-4" aria-label="Attempts to review" hidden=move || count() == 0>
                    <For each=items key=|item| item.id let:item>
                        <li><ReviewEntry game_id=game_id item=item paused=paused now=game.now /></li>
                    </For>
                </ul>
            </CatalogScope>
        </section>
    }
}

#[component]
fn ReviewEntry(
    game_id: i64,
    item: ReviewItem,
    paused: Signal<bool>,
    now: RwSignal<i64>,
) -> impl IntoView {
    let live = use_live_events();
    let (id, team_id, sent_at) = (item.id, item.team_id, item.sent_at);
    let busy = RwSignal::new(false);
    let error = RwSignal::new(String::new());
    let option = RwSignal::new(None::<String>);
    let reason = RwSignal::new(String::new());
    let needs_option = item.choice.is_some();
    let rule = move |ruling: GmRuling| {
        busy.set(true);
        error.set(String::new());
        leptos::task::spawn_local(async move {
            let result = admin_review_submission(game_id, id, ruling).await;
            // The queue's own event may already have removed this entry.
            busy.try_set(false);
            match result {
                // The server's events refresh the queue and the hand; these
                // stand in for them while the live feed is down.
                Ok(()) => {
                    for event in [
                        ServerEvent::ReviewQueueChanged { game_id },
                        ServerEvent::HandChanged { game_id, team_id },
                        ServerEvent::ScoresChanged { game_id },
                        ServerEvent::DecksChanged { game_id },
                        ServerEvent::CardNoticesChanged { game_id },
                    ] {
                        live.written(event);
                    }
                }
                Err(e) => {
                    error.try_set(error_text(&e));
                }
            }
        });
    };
    let blocked = move || paused.get() || busy.get();
    let heading = match &item.step {
        Some(step) => format!("{} · {step}", item.card_title),
        None => item.card_title.clone(),
    };
    let sender = item
        .player_name
        .clone()
        .map_or_else(|| item.team_name.clone(), |p| format!("{p} ({})", item.team_name));
    let label = heading.clone();

    view! {
        <article class="card-subtle review-entry space-y-3" aria-label=label>
            <header class="flex flex-wrap items-baseline justify-between gap-2">
                <h3 class="font-semibold">{heading}</h3>
                <span class="text-xs text-slate-400">
                    {move || format!("{sender} · {}", ago(now.get() - sent_at))}
                </span>
            </header>
            <div class="review-body">
                <div class="review-card">
                    <CardFaceView face=Signal::stored(Some(item.face.clone())) />
                </div>
                <div class="min-w-0 space-y-3">
                    <p class="text-sm text-amber-300">{item.why.clone()}</p>
                    {item.appealed.clone().map(|reason| view! {
                        <p class="text-sm">"Rejected automatically: " {reason}</p>
                    })}
                    <Evidence item=item.clone() />
                    <Checks checks=item.checks.clone() />
                    {item.choice.clone().map(|choice| view! { <Choice choice=choice /> })}
                    {item.gm_notes.clone().map(|notes| view! {
                        <ul class="gm-notes" aria-label="Gamemaster notes"><li>{notes}</li></ul>
                    })}
                    <div class="flex flex-wrap items-end gap-2">
                        {item.choice.clone().map(|choice| view! {
                            <label class="field-label">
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
                        <button type="button" class="btn-primary w-auto px-6"
                            disabled=move || blocked() || (needs_option && option.with(Option::is_none))
                            on:click=move |_| rule(GmRuling::Approve { option: option.get_untracked() })>
                            "Approve"
                        </button>
                    </div>
                    <div class="flex flex-wrap items-end gap-2">
                        <label class="field-label grow">
                            "Reason for the team (optional)"
                            <input type="text" class="input" maxlength="200"
                                placeholder="The Gamemaster didn't accept this."
                                bind:value=reason />
                        </label>
                        <button type="button" class="btn-danger-sm" disabled=blocked
                            on:click=move |_| rule(GmRuling::Reject { reason: reason.get_untracked() })>
                            "Reject"
                        </button>
                    </div>
                    <p class="alert-error" role="alert" hidden=move || error.with(String::is_empty)>
                        {move || error.get()}
                    </p>
                </div>
            </div>
        </article>
    }
    // Erased, so the keyed list's type stays within the compiler's limits.
    .into_any()
}

/// The recording, answer or location the team sent.
#[component]
fn Evidence(item: ReviewItem) -> impl IntoView {
    let src = format!("/api/media/{}", item.id);
    let media = item.mime_type.as_ref().map(|_| match item.capture {
        CaptureMode::Photo => view! {
            <a href=src.clone() target="_blank" rel="noopener">
                <img class="review-media" src=src.clone() alt="The team's photo" />
            </a>
        }
        .into_any(),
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
        {item.gps.map(|fix| view! { <Fix fix=fix /> })}
    }
}

#[component]
fn Fix(fix: ReviewFix) -> impl IntoView {
    let map = format!(
        "https://www.openstreetmap.org/?mlat={0}&mlon={1}#map=18/{0}/{1}",
        fix.lat, fix.lon
    );
    let place = format!("{:.5}, {:.5} (±{:.0} m)", fix.lat, fix.lon, fix.accuracy_m);
    let distance = match (fix.distance_m, fix.radius_m) {
        (Some(d), Some(r)) => Some(format!("{d:.0} m from the target, which allows {r:.0} m")),
        (None, Some(r)) => Some(format!("Needs to be within {r:.0} m of The Box")),
        _ => None,
    };
    view! {
        <p class="text-sm">
            <span class="text-slate-400">"Location: "</span>
            <a href=map target="_blank" rel="noopener" class="underline">{place}</a>
            {distance.map(|d| view! { <span class="block text-slate-400">{d}</span> })}
        </p>
    }
}

/// Each question's probability of yes against the limits it needed.
#[component]
fn Checks(checks: Vec<ReviewCheck>) -> impl IntoView {
    (!checks.is_empty()).then(|| {
        view! {
            <table class="review-checks w-full text-sm">
                <caption class="sr-only">"The Decision Model's answers"</caption>
                <thead>
                    <tr><th scope="col">"Question"</th><th scope="col">"Yes"</th><th scope="col">"Needs"</th></tr>
                </thead>
                <tbody>
                    {checks.into_iter().map(|check| {
                        let (mark, class) = match check.outcome {
                            Some(CheckOutcome::Pass) => ("Pass", "text-emerald-300"),
                            Some(CheckOutcome::Fail) => ("Fail", "text-rose-300"),
                            Some(CheckOutcome::Unsure) => ("Unsure", "text-amber-300"),
                            None => ("No answer", "text-slate-400"),
                        };
                        let needs = format!(
                            "≥ {} to pass, ≤ {} to fail",
                            percent(check.pass_confidence),
                            percent(1.0 - check.fail_confidence)
                        );
                        let question = if check.required {
                            check.question
                        } else {
                            format!("{} (optional)", check.question)
                        };
                        view! {
                            <tr>
                                <td>{question}</td>
                                <td class=class>{check.p_yes.map_or_else(String::new, percent)} " " {mark}</td>
                                <td class="text-slate-400">{needs}</td>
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

fn ago(secs: i64) -> String {
    match secs {
        ..60 => "just now".to_string(),
        60..3600 => format!("{} min ago", secs / 60),
        _ => format!("{} h {} min ago", secs / 3600, secs % 3600 / 60),
    }
}
