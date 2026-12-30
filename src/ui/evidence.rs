//! The evidence sheet: what a card's tab, or a checkpoint's row, opens on the
//! player's table. The evidence lands as a submission, and the card shows how
//! its check is going.
use card_studio::{
    api::evidence::submit_answer,
    card_table::{Attempt, AttemptStage, CheckpointState, Countdown, InstanceId, TableState},
    events::CardEvent,
    proving::card_step,
    schema::SINGLE_STEP_CHECKPOINT,
};
use leptos::prelude::*;
use proof::sheet::{Answer, ProofRequest, ProofSheet, Sending};

use crate::ui::hand::LiveTable;

/// The step a swipe or a row's tap names: one of the card's checkpoints, or
/// else its single proof for [`SINGLE_STEP_CHECKPOINT`].
pub fn evidence_for(state: &TableState, id: InstanceId, key: &str) -> Option<ProofRequest> {
    let card = state.card(id)?.face.card();
    let step = card
        .checkpoints
        .iter()
        .find(|step| step.id == key)
        .or(card.proof.as_ref().filter(|_| key == SINGLE_STEP_CHECKPOINT))
        .cloned()?;
    // Not what the card shows already.
    let reward = Some(step.reward.as_str()).filter(|r| !r.is_empty() && card.badge.as_deref() != Some(*r));
    let brief: Vec<&str> = step.needs().into_iter().chain(reward).collect();
    Some(ProofRequest {
        subject: card_step(id, &step.id),
        capture: step.capture,
        require_gps: step.require_gps,
        title: card.title.clone(),
        brief: (!brief.is_empty()).then(|| brief.join(" · ")),
        step: (step.id != SINGLE_STEP_CHECKPOINT).then_some(step.label),
        label_prompt: step.label_prompt,
    })
}

/// A modal sheet over the table, open while `request` is set. Sending closes
/// it and refreshes the table, whose card then shows the check.
#[component]
pub fn EvidenceSheet(
    request: RwSignal<Option<ProofRequest>>,
    table: LiveTable<TableState>,
    game_id: i64,
    team_id: i64,
    now: Signal<i64>,
) -> impl IntoView {
    let wrote = move || table.wrote(vec![CardEvent::HandChanged { game_id, team_id }.into()]);
    let on_answer = Callback::new(move |Answer { text, gps }| -> Sending {
        let subject = request.with_untracked(|r| r.as_ref().map(|r| r.subject.clone()));
        Box::pin(async move {
            let Some(subject) = subject else { return Ok(()) };
            let next = submit_answer(subject.id, subject.step, text, gps).await?;
            // The page may have gone while the request was out.
            if !table.view.is_disposed() {
                table.take(next);
                wrote();
            }
            Ok(())
        })
    });
    let on_recorded = Callback::new(move |submission_id: i64| {
        // Shown as sent until the next table arrives, or the card would
        // offer the camera again for a moment. That table may have beaten
        // the upload's own reply.
        table.view.update(|view| {
            let sent = request.with_untracked(|r| r.as_ref().map(|r| r.subject.clone()));
            let card = view.as_mut().zip(sent).and_then(|(table, sent)| {
                Some((table.cards.iter_mut().find(|c| c.instance_id == sent.id)?, sent.step))
            });
            if let Some((card, step)) = card {
                let news = card.status.attempt(&step).is_none_or(|a| a.submission_id < submission_id);
                if news && card.status.checkpoint(&step) == CheckpointState::Open {
                    card.status.attempts.insert(step, Attempt { submission_id, stage: AttemptStage::Checking });
                }
            }
        });
        wrote();
    });
    // A card on the clock keeps it in sight.
    let state = table.state();
    let due = Signal::derive(move || {
        let id = request.with(|r| r.as_ref().map(|r| r.subject.id))?;
        state.with(|s| {
            let seal = s.card(id)?.status.seal.as_ref()?;
            matches!(seal.countdown, Countdown::Running { .. } | Countdown::Paused { .. })
                .then(|| format!("{} {}", seal.kind.label(), seal.countdown.text(now.get())))
        })
    });
    view! { <ProofSheet request=request due=due on_answer=on_answer on_recorded=on_recorded /> }
}
