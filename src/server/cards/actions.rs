//! Running a card's action lists: `on_play` when it's played, `on_violation`
//! when The Box catches a broken curse, and `on_expire` when a target misses
//! its deadline. Completion rewards go through `Payout` in `rewards.rs`.
use std::collections::BTreeMap;

use super::*;
use card_studio::{
    card_view::interpolate_vars,
    schema::{ActionHook, Recipient, TargetKind},
};

use crate::server::comms::{queue_team_tx, Outgoing};

/// Who an action list runs for, relative to the play.
pub(super) struct Hook<'a> {
    pub hook: ActionHook,
    /// The card's target kind, which picks the default recipient.
    pub target_kind: TargetKind,
    /// The team that played the card. A backfire has none.
    pub player: Option<i64>,
    /// The team it was played on, if any.
    pub target: Option<i64>,
    pub source: LedgerSourceType,
    /// The card instance, for the ledger.
    pub source_id: i64,
    /// The target's deadline a message announces, so its delivery starts
    /// that clock. Only the target's own messages carry it.
    pub notice: Option<i64>,
    pub title: &'a str,
    pub vars: &'a BTreeMap<String, String>,
}

impl Hook<'_> {
    /// The deadline a message to `team` tells it about: the target's own,
    /// never another team's, so one team's text can't start another's clock.
    fn notice_for(&self, team: i64) -> Option<i64> {
        self.notice.filter(|_| self.target == Some(team))
    }
}

impl Turn<'_, '_> {
    /// Run `actions` for `hook`. Returns which teams were sent a message.
    pub(super) async fn run_actions(
        &mut self,
        hook: &Hook<'_>,
        actions: &[CardActionSpec],
    ) -> Result<Vec<i64>> {
        let mut messaged = Vec::new();
        for action in actions {
            let to = action
                .recipient()
                .unwrap_or_else(|| hook.hook.default_recipient(hook.target_kind));
            let teams = self.recipients(to, hook).await?;
            let reason = |reason: &Option<String>| reason.clone().unwrap_or_else(|| hook.title.to_string());
            match action {
                CardActionSpec::AddCash { delta, reason: why, .. } => {
                    for team in teams {
                        self.pay_cash(team, *delta, &reason(why), hook).await?;
                    }
                }
                CardActionSpec::AddTimeSecs { delta, reason: why, .. } => {
                    for team in teams {
                        record_time_delta_tx(
                            self.tx,
                            self.game,
                            team,
                            *delta,
                            &reason(why),
                            hook.source,
                            Some(hook.source_id),
                            self.now,
                        )
                        .await?;
                        self.changes.scores = true;
                    }
                }
                CardActionSpec::SendSms { body, .. } => {
                    for team in teams {
                        let text = self.fill(body, team, hook).await?;
                        if self.queue(team, Outgoing::Sms(&text), hook.notice_for(team)).await? {
                            messaged.push(team);
                        }
                    }
                }
                CardActionSpec::PlaceCall {
                    clip, fallback_sms, ..
                } => {
                    for team in teams {
                        let fallback = match fallback_sms {
                            Some(text) => Some(self.fill(text, team, hook).await?),
                            None => None,
                        };
                        let call = Outgoing::Call {
                            clip,
                            fallback: fallback.as_deref(),
                        };
                        if self.queue(team, call, hook.notice_for(team)).await? {
                            messaged.push(team);
                        }
                    }
                }
                CardActionSpec::DrawCards { .. } | CardActionSpec::GrantCurseCard { .. } => {
                    // Cards go to the team that played this one, like a
                    // reward, so a backfire gives none.
                    if hook.player.is_none() {
                        continue;
                    }
                    let payout = card_studio::rules::Payout::from_actions(std::slice::from_ref(action));
                    let session = self.session().await?;
                    let (settings, _, _) = games::settings::load(self.tx, &session).await?;
                    let role = self.role().await?;
                    self.grant(payout.grants, &settings.shop, role, hook.title).await?;
                }
                CardActionSpec::Custom { .. } => self.changes.deferred.push(action.clone()),
            }
        }
        Ok(messaged)
    }

    async fn recipients(&mut self, to: Recipient, hook: &Hook<'_>) -> Result<Vec<i64>> {
        Ok(match to {
            Recipient::SelfTeam => hook.player.into_iter().collect(),
            Recipient::Target => hook.target.into_iter().collect(),
            Recipient::Hunted => self.session().await?.hunted_team_id.into_iter().collect(),
            Recipient::AllHunters => self.hunters().await?,
        })
    }

    /// Every playing team that doesn't hold The Box.
    pub(super) async fn hunters(&mut self) -> Result<Vec<i64>> {
        Ok(sqlx::query_scalar(
            "SELECT t.id FROM teams t JOIN game_sessions g ON g.id = t.game_id
             WHERE t.game_id = ? AND t.id IS NOT g.hunted_team_id AND EXISTS (
                SELECT 1 FROM players p WHERE p.game_id = t.game_id AND p.team_id = t.id
                AND p.number_confirmed = 1)
             ORDER BY t.id",
        )
        .bind(self.game)
        .fetch_all(&mut **self.tx)
        .await?)
    }

    /// A card never takes a team below no cash.
    async fn pay_cash(&mut self, team: i64, delta: i64, reason: &str, hook: &Hook<'_>) -> Result<()> {
        let applied = if delta < 0 {
            let cash: i64 = sqlx::query_scalar(
                "SELECT coalesce(sum(delta), 0) FROM team_ledger
                 WHERE game_id = ? AND team_id = ? AND currency = 'cash'",
            )
            .bind(self.game)
            .bind(team)
            .fetch_one(&mut **self.tx)
            .await?;
            delta.max(-cash.max(0))
        } else {
            delta
        };
        let reason = match applied {
            _ if applied == delta => reason.to_string(),
            0 => format!("{reason} (-${} waived: the team had no cash)", -delta),
            _ => format!("{reason} (-${} capped to -${})", -delta, -applied),
        };
        record_ledger_tx(
            self.tx,
            self.game,
            team,
            LedgerCurrency::Cash,
            applied,
            &reason,
            hook.source,
            Some(hook.source_id),
            self.now,
        )
        .await?;
        self.changes.scores = true;
        Ok(())
    }

    /// Fill a message's `{vars}`, plus `{team_name}` and `{hunted_team_name}`.
    async fn fill(&mut self, text: &str, team: i64, hook: &Hook<'_>) -> Result<String> {
        let names: Vec<(i64, String)> = sqlx::query_as("SELECT id, team_name FROM teams WHERE game_id = ?")
            .bind(self.game)
            .fetch_all(&mut **self.tx)
            .await?;
        let hunted = self.session().await?.hunted_team_id;
        let name = |id: Option<i64>| {
            id.and_then(|id| names.iter().find(|(t, _)| *t == id))
                .map(|(_, name)| name.clone())
        };
        let mut vars = hook.vars.clone();
        vars.insert("team_name".into(), name(Some(team)).unwrap_or_default());
        vars.insert(
            "hunted_team_name".into(),
            name(hunted).unwrap_or_else(|| "the Hunted".into()),
        );
        Ok(interpolate_vars(text, &vars))
    }

    pub(super) async fn queue(&mut self, team: i64, message: Outgoing<'_>, notice: Option<i64>) -> Result<bool> {
        let queued = queue_team_tx(self.tx, self.game, team, "card", message, notice).await?;
        self.changes.comms |= queued > 0;
        Ok(queued > 0)
    }
}
