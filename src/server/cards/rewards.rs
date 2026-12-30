use super::*;
use card_studio::card_table::{CardStatus, CheckpointState};
use std::collections::BTreeSet;

use super::prompt::Proof;

impl Turn<'_, '_> {
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn approve(
        &mut self,
        id: i64,
        checkpoint: Option<&str>,
        checkpoint_option: Option<&str>,
        completion_option: Option<&str>,
        approver: Approver,
        settings: &GameSettings,
        role: Role,
    ) -> Result<()> {
        let held = self.held(id).await?;
        if held.closed.as_deref() == Some("completed") {
            return Ok(());
        }
        // A card played on the team pays nothing: doing it in time only
        // spares the team its penalty.
        let challenge = match held.provable(&mut *self.tx).await? {
            Proof::Challenge => true,
            Proof::Prompt => false,
            Proof::Play => {
                return Err(ServerFnError::new(
                    "This card is played by sending its proof, so there's nothing to mark complete",
                ))
            }
        };
        let card = &held.card;
        let mut approved: BTreeSet<String> = sqlx::query_scalar(
            "SELECT checkpoint_id FROM checkpoint_approvals WHERE instance_id = ?",
        )
        .bind(id)
        .fetch_all(&mut **self.tx)
        .await?
        .into_iter()
        .collect();
        let mut earned = None;
        if let Some(key) = checkpoint {
            let status = CardStatus::for_card(card, None, |key| approved.contains(key));
            match status.checkpoint(key) {
                CheckpointState::Approved => return Ok(()),
                CheckpointState::Locked => {
                    return Err(ServerFnError::new("Approve the previous checkpoint first"))
                }
                CheckpointState::Open => {}
            }
            let payout = card.checkpoint_payout(key, checkpoint_option)?;
            let label = card
                .checkpoints
                .iter()
                .find(|c| c.id == key)
                .map_or(key, |c| &c.label);
            sqlx::query("INSERT INTO checkpoint_approvals(instance_id,checkpoint_id,approved_by,approved_at,submission_id)
                VALUES (?,?,?,?,?)").bind(id).bind(key).bind(approver.by).bind(self.now).bind(approver.submission)
                .execute(&mut **self.tx).await?;
            // A Mark complete settles any attempt still waiting at this step.
            // A settled submission is already approved, so this never touches it.
            let queued: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM submissions
                WHERE asked_by = 'card' AND subject_id = ? AND step_id = ? AND status IN ('needs_review', 'appealed'))")
                .bind(id).bind(key).fetch_one(&mut **self.tx).await?;
            self.changes.queue |= queued;
            sqlx::query("UPDATE submissions SET status = 'cancelled', next_attempt_at = NULL
                WHERE asked_by = 'card' AND subject_id = ? AND step_id = ? AND status IN ('pending', 'needs_review', 'appealed')")
                .bind(id).bind(key).execute(&mut **self.tx).await?;
            // Nothing sent or turned down at this step matters any more, so
            // the card's deadline stops waiting for it.
            sqlx::query("UPDATE submissions SET appeal_until = NULL WHERE asked_by = 'card' AND subject_id = ? AND step_id = ?")
                .bind(id).bind(key).execute(&mut **self.tx).await?;
            sqlx::query("UPDATE capture_tokens SET sending = 0 WHERE asked_by = 'card' AND subject_id = ? AND step_id = ?")
                .bind(id).bind(key).execute(&mut **self.tx).await?;
            approved.insert(key.to_owned());
            self.changes.changed = true;
            earned = Some((format!("{} · {label}", card.title), payout));
        } else if checkpoint_option.is_some() {
            return Err(ServerFnError::new("Missing checkpoint"));
        }
        let done = card
            .checkpoints
            .iter()
            .all(|step| approved.contains(&step.id));
        // The final checkpoint and the card reward commit together. The
        // completing copy is out of the hand by then, so a curse that backfires
        // among the rewards can't take it, but not in the discard pile, or the
        // rewards could draw it again.
        if challenge && done {
            self.set_location(held.copy, "active").await?;
        }
        if let Some((reason, payout)) = earned.filter(|_| challenge) {
            self.pay(&held, &reason, payout, settings, role).await?;
        }
        if !done {
            if checkpoint.is_none() || completion_option.is_some() {
                return Err(ServerFnError::new("Finish all checkpoints first"));
            }
            // A deadline that waited for this step's verdict may run out now.
            self.changes.effects |= prompt::on_the_clock(self.tx, id).await?;
            return Ok(());
        }
        let payout = card.completion_payout(completion_option)?;
        if challenge {
            self.pay(&held, &card.title, payout, settings, role).await?;
            self.finish_lock(id).await?;
        }
        // Close the card before its deadline ends, so it leaves play as done.
        self.close(&held, "completed").await?;
        let step = match checkpoint {
            Some(key) => card.verify_step(key),
            None => card.verify.as_ref(),
        };
        self.fulfil(&held, step, approver.submission).await
    }

    async fn pay(
        &mut self,
        held: &Held,
        reason: &str,
        payout: Payout,
        settings: &GameSettings,
        role: Role,
    ) -> Result<()> {
        if payout.cash != 0 {
            record_ledger_tx(
                self.tx,
                self.game,
                self.team,
                LedgerCurrency::Cash,
                payout.cash,
                reason,
                LedgerSourceType::Card(held.card.kind),
                Some(held.id),
                self.now,
            )
            .await?;
            self.changes.scores = true;
        }
        if payout.time_secs != 0 {
            record_time_delta_tx(
                self.tx,
                self.game,
                self.team,
                payout.time_secs,
                reason,
                LedgerSourceType::Card(held.card.kind),
                Some(held.id),
                self.now,
            )
            .await?;
            self.changes.scores = true;
        }
        let messages: Vec<_> = payout
            .deferred
            .iter()
            .map(|action| format!("Run by hand · {}", action.describe()))
            .collect();
        self.changes.deferred.extend(payout.deferred);
        self.notice(reason, messages).await?;
        self.grant(payout.grants, settings, role, reason).await
    }

    /// Draw the cards a reward or action grants the team, even past its hand
    /// limit, and tell the Gamemaster about any the stock couldn't cover.
    pub(super) async fn grant(
        &mut self,
        grants: Vec<CardGrant>,
        settings: &GameSettings,
        role: Role,
        reason: &str,
    ) -> Result<()> {
        let before = self.changes.shortfalls.len();
        for grant in grants {
            match grant {
                // There's no pile to draw from.
                CardGrant::Draw { deck, count } if !deck.runs_out() => {
                    self.changes.shortfalls.push((grant, count));
                }
                CardGrant::Draw { deck, count } => {
                    for drawn in 0..count {
                        if self.draw(deck, "reward").await?.is_none() {
                            self.changes.shortfalls.push((grant, count - drawn));
                            break;
                        }
                    }
                }
                CardGrant::Mystery {
                    deck,
                    risk_free,
                    rarity_min,
                    rarity_max,
                } => {
                    let order = stock::Order::Reward {
                        risk_free,
                        min: rarity_min,
                        max: rarity_max,
                    };
                    let drawn = match settings.of(deck).odds {
                        Some(odds) => self.unseen(deck, &odds, role, order).await?,
                        None => None,
                    };
                    if drawn.is_none() {
                        self.changes.shortfalls.push((grant, 1));
                    }
                }
            }
        }
        let mut messages = Vec::new();
        for (grant, missing) in &self.changes.shortfalls[before..] {
            let (CardGrant::Draw { deck, .. } | CardGrant::Mystery { deck, .. }) = grant;
            messages.push(format!(
                "Could not draw {missing} {} reward card(s). No eligible stock remains.",
                deck.one()
            ));
        }
        self.notice(reason, messages).await
    }

    /// Leave the Gamemasters a note about this team's card.
    async fn notice(&mut self, reason: &str, messages: Vec<String>) -> Result<()> {
        for message in messages {
            sqlx::query("INSERT INTO game_card_notices(game_id, team_id, reason, message) VALUES (?, ?, ?, ?)")
                .bind(self.game).bind(self.team).bind(reason).bind(message).execute(&mut **self.tx).await?;
        }
        Ok(())
    }
}
