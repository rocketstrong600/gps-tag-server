//! The evidence sheet: what a card's tab, or a checkpoint's row, opens on the
//! player's table.
//! Photos, clips and voice recordings go through a full-screen viewfinder,
//! with Retake and Send; typed answers, locations and honor-system steps get a
//! short form. Either way the evidence lands as a submission, and the card
//! shows how its check is going.
//!
//! The browser calls live in `device`, which the server build replaces with
//! a stub: the sheet opens only on a tap, so it never renders on the server.
use std::time::Duration;

use card_studio::{
    card_table::{Attempt, AttemptStage, CheckpointState, Countdown, InstanceId, PlayerCheckpoint, TableState},
    schema::{CaptureMode, SINGLE_STEP_CHECKPOINT},
};
use proof::{api::open_capture, model::CaptureTicket};
use proof::capture::{CameraRequest, CaptureProfile, ClipLength, Facing, UploadMeta, MAX_ANSWER_CHARS};
use leptos::{html, prelude::*, task::spawn_local};

use crate::{
    api::submissions::{card_step, submit_answer},
    models::{FlowEvent, ServerEvent, TeamPhotoStatus},
    ui::{error_text, hand::LiveTable},
};

#[cfg_attr(feature = "hydrate", path = "camera/device.rs")]
#[cfg_attr(not(feature = "hydrate"), path = "camera/stub.rs")]
mod device;

/// A fresh, accurate fix of the phone's location, for a card that measures
/// from the player.
pub async fn locate() -> Result<flow::gps::Position, String> {
    let fix = device::locate().await?;
    Ok(flow::gps::Position {
        lat: fix.lat,
        lon: fix.lon,
        accuracy_m: fix.accuracy_m,
    })
}

/// The step a card asked to send evidence for.
#[derive(Clone, Debug, PartialEq)]
pub struct EvidenceRequest {
    pub instance: InstanceId,
    pub step: PlayerCheckpoint,
    /// The card's title, for the sheet's heading.
    pub title: String,
    /// What to know before sending that the card doesn't show: which camera,
    /// who sees it, what this step pays.
    pub brief: Option<String>,
}

/// Evidence on its way in.
enum Sent {
    /// An answer, with the table it led to.
    Answer(TableState),
    /// A recording, by submission. The table has to be asked for.
    Recording(i64),
}

/// Why the camera or microphone didn't open.
#[derive(Clone, Debug, PartialEq)]
pub enum Blocked {
    /// The page isn't on HTTPS, so the browser hides the devices.
    Insecure,
    /// The player or the browser's settings refused.
    Denied,
    /// No such device, or none that fits.
    Missing,
    /// Another app holds it.
    Busy,
    Other(String),
}

impl Blocked {
    /// The reason in words, for `what`: "camera", "microphone", "camera and
    /// microphone" or "location".
    pub fn explain(&self, what: &str) -> String {
        match self {
            Self::Insecure => format!(
                "The {what} only works on a secure page. Open the game from its https:// address, then try again."
            ),
            Self::Denied => format!(
                "Access to the {what} is blocked. Allow it for this site in the browser's settings (tap the icon beside the address), then try again."
            ),
            Self::Missing => format!("The game can't find the {what} on this phone."),
            Self::Busy => format!("Another app is using the {what}. Close it, then try again."),
            Self::Other(detail) => format!("Couldn't open the {what}: {detail}"),
        }
    }
}

/// Why an upload didn't land.
#[derive(Clone, Debug, PartialEq)]
pub struct Refused {
    /// The capture token ran out; a new one may succeed.
    pub expired: bool,
    pub message: String,
}

impl Refused {
    pub fn other(message: String) -> Self {
        Self {
            expired: false,
            message,
        }
    }
}

/// A modal sheet over the table, open while `request` is set. Sending closes
/// it and refreshes the table, whose card then shows the check.
#[component]
pub fn EvidenceSheet(
    request: RwSignal<Option<EvidenceRequest>>,
    table: LiveTable<TableState>,
    game_id: i64,
    team_id: i64,
    now: Signal<i64>,
) -> impl IntoView {
    let dialog = NodeRef::<html::Dialog>::new();
    // An upload in flight; the sheet stays open until it lands.
    let busy = RwSignal::new(false);
    Effect::new(move |_| {
        let open = request.with(Option::is_some);
        #[cfg(feature = "hydrate")]
        if let Some(dialog) = dialog.get() {
            if open && !dialog.open() {
                let _ = dialog.show_modal();
            } else if !open && dialog.open() {
                dialog.close();
            }
        }
        #[cfg(not(feature = "hydrate"))]
        let _ = open;
    });
    let close = Callback::new(move |()| {
        if !busy.get_untracked() {
            request.set(None);
        }
    });
    let finish = Callback::new(move |sent: Sent| {
        match sent {
            Sent::Answer(next) => table.take(next),
            // Shown as sent until the next table arrives, or the card would
            // offer the camera again for a moment. That table may have beaten
            // the upload's own reply.
            Sent::Recording(submission_id) => table.view.update(|view| {
                let sent = request.with_untracked(|r| r.as_ref().map(|r| (r.instance, r.step.id.clone())));
                let card = view.as_mut().zip(sent).and_then(|(table, (id, step))| {
                    Some((table.cards.iter_mut().find(|c| c.instance_id == id)?, step))
                });
                if let Some((card, step)) = card {
                    let news = card.status.attempt(&step).is_none_or(|a| a.submission_id < submission_id);
                    if news && card.status.checkpoint(&step) == CheckpointState::Open {
                        card.status.attempts.insert(step, Attempt { submission_id, stage: AttemptStage::Checking });
                    }
                }
            }),
        }
        table.wrote(vec![ServerEvent::HandChanged { game_id, team_id }.into()]);
        busy.set(false);
        request.set(None);
    });
    // A card on the clock keeps it in sight, whatever the camera is doing.
    let state = table.state();
    let due = Signal::derive(move || {
        let id = request.with(|r| r.as_ref().map(|r| r.instance))?;
        state.with(|s| {
            let seal = s.card(id)?.status.seal.as_ref()?;
            matches!(seal.countdown, Countdown::Running { .. } | Countdown::Paused { .. })
                .then(|| format!("{} {}", seal.kind.label(), seal.countdown.text(now.get())))
        })
    });
    view! {
        <dialog node_ref=dialog class="evidence-sheet" aria-label="Send proof"
            on:close=move |_| request.set(None)
            on:cancel=move |ev: leptos::ev::Event| if busy.get_untracked() { ev.prevent_default() }>
            {move || request.get().map(|request| match request.step.capture {
                CaptureMode::Photo | CaptureMode::Video | CaptureMode::Audio => view! {
                    <Camera job=CameraJob::Proof(StoredValue::new(request), finish)
                        due=due busy=busy on_close=close />
                }.into_any(),
                CaptureMode::Gps | CaptureMode::Text | CaptureMode::None => view! {
                    <AnswerForm request=request due=due busy=busy on_close=close on_sent=finish />
                }.into_any(),
            })}
        </dialog>
    }
}

/// Keep the open camera outside the roster list. Other teams joining must
/// not close the viewfinder or discard a photo under review.
#[component]
pub fn TeamCamera(request: RwSignal<Option<TeamPhotoStatus>>) -> impl IntoView {
    let dialog = NodeRef::<html::Dialog>::new();
    let busy = RwSignal::new(false);
    let live = crate::ui::events::use_live_events();
    let close = Callback::new(move |()| request.set(None));
    #[cfg(feature = "hydrate")]
    Effect::new(move |_| {
        let open = request.with(Option::is_some);
        if let Some(dialog) = dialog.get() {
            if open && !dialog.open() {
                let _ = dialog.show_modal();
            } else if !open && dialog.open() {
                dialog.close();
            }
        }
    });
    view! {
        <dialog node_ref=dialog class="evidence-sheet" aria-label="Team photo"
            on:close=move |_| request.set(None)
            on:cancel=move |ev: leptos::ev::Event| if busy.get_untracked() { ev.prevent_default() }>
            {move || request.get().map(|photo| {
                let sent = Callback::new(move |()| {
                    live.written(FlowEvent::RosterChanged { game_id: photo.game_id });
                    close.run(());
                });
                view! {
                    <Camera job=CameraJob::Team(photo, sent) due=Signal::stored(None) busy=busy on_close=close />
                }
            })}
        </dialog>
    }
}

/// The sheet's heading: the card, the step, the time left and the way out.
#[component]
fn SheetBar(
    request: Option<EvidenceRequest>,
    due: Signal<Option<String>>,
    #[prop(into)] sending: Signal<bool>,
    close_label: &'static str,
    on_close: Callback<()>,
) -> impl IntoView {
    let (title, step, brief) = match request {
        Some(EvidenceRequest { step, title, brief, .. }) =>
            (title, (step.id != SINGLE_STEP_CHECKPOINT).then_some(step.label), brief),
        None => ("Team photo".into(), None, Some("Fit everyone in, including what you’re wearing. Players see a small copy. Only the Gamemaster sees it full size.".into())),
    };
    view! {
        <header class="camera-bar">
            <div class="camera-title">
                <h2>{title}</h2>
                {step.map(|label| view! { <p>{label}</p> })}
            </div>
            <Show when=move || due.with(Option::is_some)>
                <span class="camera-due" role="timer">{move || due.get()}</span>
            </Show>
            <button type="button" class="camera-close" aria-label=close_label
                disabled=sending on:click=move |_| on_close.run(())>"✕"</button>
        </header>
        {brief.map(|brief| view! { <p class="camera-brief">{brief}</p> })}
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Phase {
    /// Fetching the capture token, then opening the devices.
    Starting,
    Live,
    Recording,
    Review,
    Sending,
    /// The camera can't go on, and why.
    Stopped(String),
}

#[derive(Clone, Copy)]
enum CameraJob {
    Proof(StoredValue<EvidenceRequest>, Callback<Sent>),
    Team(TeamPhotoStatus, Callback<()>),
}

fn team_profile() -> CaptureProfile {
    use proof::capture::{PHOTO_IDEAL_SIZE, PHOTO_JPEG_QUALITY};
    CaptureProfile::Photo {
        camera: CameraRequest {
            facing: Facing::User,
            switchable: true,
            width: PHOTO_IDEAL_SIZE.0,
            height: PHOTO_IDEAL_SIZE.1,
            frame_rate: None,
        },
        max_edge: crate::models::TEAM_PHOTO_MAX_EDGE,
        jpeg_quality: PHOTO_JPEG_QUALITY,
    }
}

/// The viewfinder: live preview, then the take to review, then the upload.
#[component]
fn Camera(
    job: CameraJob,
    busy: RwSignal<bool>,
    due: Signal<Option<String>>,
    on_close: Callback<()>,
) -> impl IntoView {
    let request = match job {
        CameraJob::Proof(proof, _) => Some(proof.get_value()),
        CameraJob::Team(..) => None,
    };
    let mode = request.as_ref().map_or(CaptureMode::Photo, |r| r.step.capture);
    let require_gps = request.as_ref().is_some_and(|r| r.step.require_gps);
    // What the team says the take shows, when the card asks. Kept across retakes.
    let label_prompt = StoredValue::new(request.as_ref().and_then(|r| r.step.label_prompt.clone()));
    let label = RwSignal::new(String::new());
    let labelled = move || {
        label_prompt.with_value(Option::is_none) || !label.with(|l| l.trim().is_empty())
    };

    let phase = RwSignal::new(Phase::Starting);
    let ticket = RwSignal::new(None::<CaptureTicket>);
    let facing = RwSignal::new(if request.is_none() { Facing::User } else { Facing::Environment });
    let stream = StoredValue::new_local(None::<device::Stream>);
    let recording = StoredValue::new_local(None::<device::Recording>);
    let take = StoredValue::new_local(None::<device::Take>);
    let timer = StoredValue::new_local(None::<IntervalHandle>);
    let preview = RwSignal::new(None::<String>);
    let elapsed = RwSignal::new(0u32);
    let progress = RwSignal::new(None::<f64>);
    let error = RwSignal::new(String::new());
    let video = NodeRef::<html::Video>::new();

    Effect::new(move |_| busy.set(phase.get() == Phase::Sending));
    on_cleanup(move || {
        if let Some(handle) = timer.try_update_value(Option::take).flatten() {
            handle.clear();
        }
        // Dropping these turns the camera off and frees the take.
        recording.try_set_value(None);
        take.try_set_value(None);
        stream.try_set_value(None);
    });

    let profile = move || match job {
        CameraJob::Team(..) => Some(team_profile()),
        CameraJob::Proof(..) => ticket.with(|t| t.as_ref().map(|t| t.profile)),
    };
    let clip = move || profile().and_then(|p| clip_length(&p));

    let open = move || {
        phase.set(Phase::Starting);
        error.set(String::new());
        // Some phones open one camera at a time, so the old one goes first.
        stream.set_value(None);
        let held = ticket.get_untracked();
        let chosen = facing.get_untracked();
        spawn_local(async move {
            let (current, side) = match (job, held) {
                (CameraJob::Team(..), _) => (team_profile(), chosen),
                (_, Some(current)) => (current.profile, chosen),
                (CameraJob::Proof(proof, _), None) => {
                    let r = proof.get_value();
                    let issued = open_capture(card_step(r.instance, &r.step.id)).await;
                    if phase.is_disposed() {
                        return;
                    }
                    let issued = match issued {
                        Ok(issued) => issued,
                        Err(e) => return phase.set(Phase::Stopped(error_text(&e))),
                    };
                    let side = camera(&issued.profile).map_or(chosen, |c| c.facing);
                    let current = issued.profile;
                    ticket.set(Some(issued));
                    facing.set(side);
                    (current, side)
                }
            };
            let opened = device::Stream::open(&current, side).await;
            if phase.is_disposed() {
                return;
            }
            match opened {
                Ok(opened) => {
                    opened.show(video);
                    stream.set_value(Some(opened));
                    phase.set(Phase::Live);
                }
                Err(why) => phase.set(Phase::Stopped(why.explain(devices(&current)))),
            }
        });
    };
    Effect::new(move |_| open());

    let review = move |next: device::Take| {
        preview.set(Some(next.url()));
        take.set_value(Some(next));
        phase.set(Phase::Review);
    };
    let shoot = move || {
        let Some(CaptureProfile::Photo {
            max_edge,
            jpeg_quality,
            ..
        }) = profile()
        else {
            return;
        };
        error.set(String::new());
        spawn_local(async move {
            let shot = device::snap(video, max_edge, jpeg_quality).await;
            if phase.is_disposed() {
                return;
            }
            match shot {
                Ok(shot) => review(shot),
                Err(message) => error.set(message),
            }
        });
    };
    let stop = move || {
        if let Some(handle) = timer.try_update_value(Option::take).flatten() {
            handle.clear();
        }
        let Some(clip) = recording.try_update_value(Option::take).flatten() else {
            return;
        };
        spawn_local(async move {
            let finished = clip.finish().await;
            if phase.is_disposed() {
                return;
            }
            match finished {
                Ok(finished) => review(finished),
                Err(message) => {
                    error.set(message);
                    phase.set(Phase::Live);
                }
            }
        });
    };
    let record = move || {
        let (Some(profile), Some(length)) = (profile(), clip()) else {
            return;
        };
        error.set(String::new());
        let started = stream.with_value(|s| s.as_ref().map(|s| s.record(&profile)));
        match started {
            Some(Ok(started)) => {
                recording.set_value(Some(started));
                elapsed.set(0);
                phase.set(Phase::Recording);
                let limit = u32::from(length.max_secs) * 1000;
                let tick = move || {
                    let ms = recording
                        .try_with_value(|r| r.as_ref().map(device::Recording::elapsed_ms))
                        .flatten()
                        .unwrap_or(0);
                    elapsed.set(ms);
                    if ms >= limit {
                        stop();
                    }
                };
                timer.set_value(set_interval_with_handle(tick, Duration::from_millis(200)).ok());
            }
            Some(Err(message)) => error.set(message),
            None => error.set("The camera isn't open yet.".into()),
        }
    };
    let retake = move || {
        take.set_value(None);
        preview.set(None);
        error.set(String::new());
        phase.set(Phase::Live);
    };
    let switch = move || {
        facing.update(|f| {
            *f = match f {
                Facing::Environment => Facing::User,
                Facing::User => Facing::Environment,
            }
        });
        open();
    };
    let send = move || {
        let Some(evidence) = take.with_value(|t| t.as_ref().map(device::Take::evidence)) else {
            return;
        };
        let typed = label_prompt
            .with_value(Option::is_some)
            .then(|| label.get_untracked().trim().to_owned());
        let fail = move |message: String| {
            error.set(message);
            phase.set(Phase::Review);
        };
        error.set(String::new());
        progress.set(None);
        phase.set(Phase::Sending);
        spawn_local(async move {
            let (proof, on_sent) = match job {
                CameraJob::Team(photo, sent) => {
                    progress.set(Some(0.0));
                    let result = device::upload_team_photo(photo, evidence, move |part| {
                        progress.try_set(Some(part));
                    }).await;
                    if !phase.is_disposed() {
                        match result {
                            Ok(()) => sent.run(()),
                            Err(e) => fail(e.message),
                        }
                    }
                    return;
                }
                CameraJob::Proof(proof, on_sent) => (proof, on_sent),
            };
            let mut renewed = false;
            loop {
                // Located on each try, so the fix's age is counted from the
                // upload it goes with.
                let gps = if require_gps {
                    match device::locate().await {
                        Ok(fix) => Some(fix),
                        Err(message) => return fail(message),
                    }
                } else {
                    None
                };
                let meta = UploadMeta {
                    capture: evidence.meta,
                    gps,
                    label: typed.clone(),
                };
                if phase.is_disposed() {
                    return;
                }
                let Some(current) = ticket.get_untracked() else {
                    return fail("The camera has no capture to send. Close it and try again.".into());
                };
                progress.set(Some(0.0));
                let sent = device::upload(&current.token, &meta, evidence.clone(), move |part| {
                    progress.set(Some(part))
                })
                .await;
                if phase.is_disposed() {
                    return;
                }
                match sent {
                    Ok(submission) => return on_sent.run(Sent::Recording(submission)),
                    // A long take can outlast its token; one fresh token is
                    // enough, as it lasts as long as the first.
                    Err(refused) if refused.expired && !renewed => {
                        renewed = true;
                        let r = proof.get_value();
                        match open_capture(card_step(r.instance, &r.step.id)).await {
                            Ok(issued) => ticket.set(Some(issued)),
                            Err(e) => return fail(error_text(&e)),
                        }
                    }
                    Err(refused) => return fail(refused.message),
                }
            }
        });
    };

    let at = move |p: Phase| phase.with(|current| *current == p);
    let switchable = move || {
        profile()
            .and_then(|p| camera(&p))
            .is_some_and(|c| c.switchable)
    };
    let audio_only = mode == CaptureMode::Audio;
    let watching = move || !audio_only && (at(Phase::Live) || at(Phase::Recording));
    let shown = move || {
        (at(Phase::Review) || at(Phase::Sending))
            .then(|| preview.get())
            .flatten()
            .map(|url| match mode {
                CaptureMode::Photo => {
                    view! { <img class="take" src=url alt="The photo you took" /> }.into_any()
                }
                CaptureMode::Video => view! {
                    <video class="take" src=url controls=true playsinline=true></video>
                }
                .into_any(),
                _ => view! { <audio class="take" src=url controls=true></audio> }.into_any(),
            })
    };
    let status = move || match phase.get() {
        Phase::Starting => Some(view! { <p class="camera-status">"Opening…"</p> }.into_any()),
        Phase::Stopped(message) => Some(
            view! {
                <div class="camera-blocked" role="alert">
                    <p>{message}</p>
                    <button type="button" class="btn-secondary" on:click=move |_| open()>
                        "Try again"
                    </button>
                </div>
            }
            .into_any(),
        ),
        Phase::Live if audio_only => {
            Some(view! { <p class="camera-status mic">"Ready to record"</p> }.into_any())
        }
        Phase::Recording if audio_only => Some(
            view! { <p class="camera-status mic recording">"Recording…"</p> }.into_any(),
        ),
        _ => None,
    };
    let clock = move || {
        let length = clip()?;
        let running = at(Phase::Recording);
        (running || at(Phase::Live)).then(|| {
            let shown = if running { elapsed.get() } else { 0 };
            view! {
                <p class="camera-clock" class:recording=running role="timer">
                    {format!("{} / {}", minutes(shown), minutes(u32::from(length.max_secs) * 1000))}
                </p>
            }
        })
    };
    let hint = move || {
        let length = clip()?;
        let at_least = length.min_secs > 0;
        Some(if at_least {
            format!(
                "At least {} s, up to {} s. It stops by itself.",
                length.min_secs, length.max_secs
            )
        } else {
            format!("Up to {} s. It stops by itself.", length.max_secs)
        })
    };
    let can_stop = move || {
        clip().is_some_and(|length| elapsed.get() >= u32::from(length.min_secs) * 1000)
    };
    let controls = move || match phase.get() {
        Phase::Live => view! {
            <div class="camera-row">
                <Show when=switchable fallback=|| view! { <span class="camera-spacer"></span> }>
                    <button type="button" class="camera-side" aria-label="Switch camera"
                        on:click=move |_| switch()>"⟲"</button>
                </Show>
                {if mode == CaptureMode::Photo {
                    view! {
                        <button type="button" class="shutter" aria-label="Take photo"
                            on:click=move |_| shoot()></button>
                    }.into_any()
                } else {
                    view! {
                        <button type="button" class="shutter record" aria-label="Start recording"
                            on:click=move |_| record()></button>
                    }.into_any()
                }}
                <span class="camera-spacer"></span>
            </div>
            <p class="camera-hint">{hint}</p>
        }
        .into_any(),
        Phase::Recording => view! {
            <div class="camera-row">
                <span class="camera-spacer"></span>
                <button type="button" class="shutter stop" aria-label="Stop recording"
                    disabled=move || !can_stop() on:click=move |_| stop()></button>
                <span class="camera-spacer"></span>
            </div>
            <p class="camera-hint">{hint}</p>
        }
        .into_any(),
        Phase::Review => view! {
            {label_prompt.get_value().map(|prompt| view! {
                <input type="text" class="answer-text camera-label" maxlength=MAX_ANSWER_CHARS.to_string()
                    aria-label=prompt.clone() placeholder=prompt bind:value=label />
            })}
            <div class="camera-row review">
                <button type="button" class="btn-secondary" on:click=move |_| retake()>"Retake"</button>
                <button type="button" class="btn-primary" disabled=move || !labelled()
                    on:click=move |_| send()>"Send"</button>
            </div>
            {require_gps.then(|| view! { <p class="camera-hint">"Your location is sent with it."</p> })}
        }
        .into_any(),
        Phase::Sending => view! {
            <div class="camera-sending" role="status">
                {move || match progress.get() {
                    None => view! { <p>"Finding your location…"</p> }.into_any(),
                    Some(part) => {
                        let percent = (part * 100.0).round().clamp(0.0, 100.0);
                        view! {
                            <p>{format!("Sending… {percent}%")}</p>
                            <progress max="100" value=percent></progress>
                        }.into_any()
                    }
                }}
            </div>
        }
        .into_any(),
        Phase::Starting | Phase::Stopped(_) => ().into_any(),
    };

    view! {
        <div class="camera" class:audio-only=audio_only>
            <SheetBar request=request due=due sending=Signal::derive(move || at(Phase::Sending))
                close_label="Close the camera" on_close=on_close />
            <div class="camera-stage">
                <video node_ref=video class="viewfinder"
                    class:mirror=move || facing.get() == Facing::User
                    autoplay=true playsinline=true muted=true
                    hidden=move || !watching()></video>
                {shown}
                {status}
                {clock}
            </div>
            <p class="camera-error" role="alert">{move || error.get()}</p>
            <footer class="camera-controls">{controls}</footer>
        </div>
    }
}

/// The short form for evidence without a recording: a typed answer, the
/// phone's location, or a claim on the honor system.
#[component]
fn AnswerForm(
    request: EvidenceRequest,
    busy: RwSignal<bool>,
    due: Signal<Option<String>>,
    on_close: Callback<()>,
    on_sent: Callback<Sent>,
) -> impl IntoView {
    let EvidenceRequest { instance, step, .. } = request.clone();
    let mode = step.capture;
    let require_gps = step.require_gps;
    let checkpoint = StoredValue::new(step.id.clone());
    let answer = RwSignal::new(String::new());
    let error = RwSignal::new(String::new());
    // `Some(true)` while finding the location, `Some(false)` while sending.
    let working = RwSignal::new(None::<bool>);
    Effect::new(move |_| busy.set(working.with(Option::is_some)));

    let typed = mode == CaptureMode::Text;
    let ready = move || !typed || !answer.with(|a| a.trim().is_empty());
    let submit = move || {
        let text = typed.then(|| answer.get_untracked());
        let fail = move |message: String| {
            error.set(message);
            working.set(None);
        };
        error.set(String::new());
        working.set(Some(require_gps));
        spawn_local(async move {
            let gps = if require_gps {
                match device::locate().await {
                    Ok(fix) => Some(fix),
                    Err(message) => return fail(message),
                }
            } else {
                None
            };
            if working.is_disposed() {
                return;
            }
            working.set(Some(false));
            match submit_answer(instance, checkpoint.get_value(), text, gps).await {
                Ok(next) => on_sent.run(Sent::Answer(next)),
                Err(e) => fail(error_text(&e)),
            }
        });
    };
    let (intro, action) = match mode {
        CaptureMode::Text => ("Type your answer.", "Send answer"),
        CaptureMode::Gps => ("This sends where your phone is now.", "Send my location"),
        _ => ("Tell the game this step is done.", "It's done"),
    };

    view! {
        <form class="answer-form" on:submit=move |ev| {
            ev.prevent_default();
            if ready() && working.get_untracked().is_none() {
                submit();
            }
        }>
            <SheetBar request=Some(request) due=due sending=Signal::derive(move || working.with(Option::is_some))
                close_label="Close" on_close=on_close />
            <p class="answer-intro">{intro}</p>
            {typed.then(|| view! {
                <textarea class="answer-text" rows="3" maxlength=MAX_ANSWER_CHARS.to_string()
                    aria-label="Your answer" placeholder="Your answer" bind:value=answer></textarea>
                <p class="answer-count">
                    {move || format!("{} / {MAX_ANSWER_CHARS}", answer.with(|a| a.chars().count()))}
                </p>
            })}
            {(require_gps && mode != CaptureMode::Gps)
                .then(|| view! { <p class="camera-hint">"Your location is sent with it."</p> })}
            <p class="camera-error" role="alert">{move || error.get()}</p>
            <button type="submit" class="btn-primary"
                disabled=move || !ready() || working.with(Option::is_some)>
                {move || match working.get() {
                    Some(true) => "Finding your location…",
                    Some(false) => "Sending…",
                    None => action,
                }}
            </button>
        </form>
    }
}

/// The devices a profile opens, for the reason it was refused.
fn devices(profile: &CaptureProfile) -> &'static str {
    match profile {
        CaptureProfile::Photo { .. }
        | CaptureProfile::Video {
            audio_bits_per_second: None,
            ..
        } => "camera",
        CaptureProfile::Video { .. } => "camera and microphone",
        CaptureProfile::Audio { .. } => "microphone",
    }
}

fn camera(profile: &CaptureProfile) -> Option<CameraRequest> {
    match profile {
        CaptureProfile::Photo { camera, .. } | CaptureProfile::Video { camera, .. } => {
            Some(*camera)
        }
        CaptureProfile::Audio { .. } => None,
    }
}

fn clip_length(profile: &CaptureProfile) -> Option<ClipLength> {
    match profile {
        CaptureProfile::Video { clip, .. } | CaptureProfile::Audio { clip, .. } => Some(*clip),
        CaptureProfile::Photo { .. } => None,
    }
}

/// `m:ss`.
fn minutes(ms: u32) -> String {
    let secs = ms / 1000;
    format!("{}:{:02}", secs / 60, secs % 60)
}
