use super::*;
use card_studio::card_table::{CardStatus, CheckpointState};
use std::collections::BTreeSet;

impl Turn<'_, '_> {
    pub(super) async fn approve(
        &mut self,
        id: i64,
        checkpoint: Option<&str>,
        checkpoint_option: Option<&str>,
        completion_option: Option<&str>,
        shop: ShopSettings,
        role: TeamRole,
    ) -> Result<()> {
        let held = self.held(id).await?;
        if held.closed.as_deref() == Some("completed") {
            return Ok(());
        }
        held.require_challenge()?;
        let card = &held.card;
        let mut approved: BTreeSet<String> = sqlx::query_scalar(
            "SELECT checkpoint_id FROM checkpoint_approvals WHERE instance_id = ?",
        )
        .bind(id)
        .fetch_all(&mut **self.tx)
        .await?
        .into_iter()
        .collect();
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
            sqlx::query("INSERT INTO checkpoint_approvals(instance_id,checkpoint_id,approved_by,approved_at)
                VALUES (?,?,'gm',?)").bind(id).bind(key).bind(self.now).execute(&mut **self.tx).await?;
            approved.insert(key.to_owned());
            self.changes.changed = true;
            self.pay(id, &format!("{} · {label}", card.title), payout, shop, role)
                .await?;
        } else if checkpoint_option.is_some() {
            return Err(ServerFnError::new("Missing checkpoint"));
        }
        if !card
            .checkpoints
            .iter()
            .all(|step| approved.contains(&step.id))
        {
            if checkpoint.is_none() || completion_option.is_some() {
                return Err(ServerFnError::new("Finish all checkpoints first"));
            }
            return Ok(());
        }
        // The final checkpoint and the card reward commit together. Keep the
        // completing copy out of circulation until grants have been drawn.
        let payout = card.completion_payout(completion_option)?;
        self.pay(id, &card.title, payout, shop, role).await?;
        self.close(&held, "completed").await?;
        self.complete_lock(id).await
    }

    async fn pay(
        &mut self,
        id: i64,
        reason: &str,
        payout: Payout,
        shop: ShopSettings,
        role: TeamRole,
    ) -> Result<()> {
        if payout.cash != 0 {
            record_ledger_tx(
                self.tx,
                self.game,
                self.team,
                LedgerCurrency::Cash,
                payout.cash,
                reason,
                LedgerSourceType::Challenge,
                Some(id),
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
                LedgerSourceType::Challenge,
                Some(id),
                self.now,
            )
            .await?;
            self.changes.scores = true;
        }
        self.changes.deferred.extend(payout.deferred);
        for grant in payout.grants {
            match grant {
                CardGrant::Draw { deck, count } => {
                    let kind = match deck {
                        CardKind::Challenge => "challenge",
                        CardKind::Curse => "curse",
                        CardKind::Powerup => {
                            self.changes.shortfalls.push((grant, count));
                            continue;
                        }
                    };
                    for drawn in 0..count {
                        if self.draw(kind, "reward").await?.is_none() {
                            self.changes.shortfalls.push((grant, count - drawn));
                            break;
                        }
                    }
                }
                CardGrant::Curse {
                    risk_free,
                    rarity_min,
                    rarity_max,
                } => {
                    let order = stock::CurseOrder::Reward {
                        risk_free,
                        min: rarity_min,
                        max: rarity_max,
                    };
                    if self.curse(shop, role, order).await?.is_none() {
                        self.changes.shortfalls.push((grant, 1));
                    }
                }
            }
        }
        Ok(())
    }
}
