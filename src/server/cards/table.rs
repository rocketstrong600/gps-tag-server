//! What a team sees of its cards: the table UI's own types, read from the
//! database. Only the team's own instances, pile counts and player-safe faces
//! leave here; deck contents and GM notes never do.
use super::*;
use card_studio::{
    card_table::{
        AcquiredVia, Attempt, AttemptStage, CardCatalog, CardDestination, CardFace, CardStatus,
        CheckpointState, ClaimLock, Countdown, InPlay, InstanceId, Missed, OddsQuote, PackStyle,
        Seal, SealKind, ShopOffer, Supply, TableCard, TableState,
    },
    rules::DeckEntry,
    schema::{CardTemplateDef, PackFontDef, SINGLE_STEP_CHECKPOINT},
};
use sqlx::SqliteConnection;
use std::collections::BTreeMap;

use crate::{
    api::hand::{BackfireAlert, GameCard},
    duration::short,
    models::{GameSession, TimedEffectKind},
    server::pack_snapshot::game_channel_defs,
};

use super::{effect, waits::Waits};

/// Templates, fonts and channels for every pack in a started game's snapshot,
/// with artwork served from the snapshot rather than the packs on disk.
pub async fn catalog(conn: &mut SqliteConnection, game: i64) -> Result<CardCatalog> {
    let channels = game_channel_defs(&mut *conn, game)
        .await
        .map_err(ServerFnError::new)?;
    let rows: Vec<(String, String, String, String)> = sqlx::query_as(
        "SELECT pack_id, template_key, layout_json, fonts_json FROM game_card_templates
         WHERE game_id = ? ORDER BY pack_id, template_key",
    )
    .bind(game)
    .fetch_all(&mut *conn)
    .await?;
    let mut packs = BTreeMap::<String, PackStyle>::new();
    for (pack_id, key, layout, fonts) in rows {
        let style = packs.entry(pack_id.clone()).or_insert_with(|| PackStyle {
            asset_base_url: Some(format!("/api/games/{game}/pack-assets/{pack_id}")),
            channels: channels.clone(),
            ..PackStyle::default()
        });
        style
            .templates
            .insert(key, serde_json::from_str::<CardTemplateDef>(&layout)?);
        style
            .fonts
            .extend(serde_json::from_str::<BTreeMap<String, PackFontDef>>(
                &fonts,
            )?);
    }
    let mut backs = BTreeMap::new();
    for kind in CardKind::all().filter(|kind| kind.has_pile()) {
        backs.insert(kind, pile_back(conn, game, &packs, &kind.id).await?);
    }
    Ok(CardCatalog { packs, backs })
}

/// A template named after the pile, else the template of the pile's first card.
async fn pile_back(
    conn: &mut SqliteConnection,
    game: i64,
    packs: &BTreeMap<String, PackStyle>,
    kind: &str,
) -> Result<String> {
    if let Some(url) = packs.iter().find_map(|(id, s)| s.back_url(id, kind)) {
        return Ok(url);
    }
    let first: Option<(String, String)> = sqlx::query_as(
        "SELECT pack_id, template_key FROM game_cards WHERE game_id = ? AND kind = ?
         ORDER BY pack_id, id LIMIT 1",
    )
    .bind(game)
    .bind(kind)
    .fetch_optional(conn)
    .await?;
    Ok(first
        .and_then(|(pack, template)| packs.get(&pack)?.back_url(&pack, &template))
        .unwrap_or_default())
}

/// The latest attempt at one step of a held card.
#[derive(sqlx::FromRow)]
struct AttemptRow {
    id: i64,
    instance_id: i64,
    checkpoint_id: String,
    status: String,
    reason: Option<String>,
    decided_by: Option<String>,
    appeal_until: Option<i64>,
}

/// One team's table. Read it in one transaction so the piles, hand and lock
/// agree with the revision.
pub async fn table(
    conn: &mut SqliteConnection,
    game: &GameSession,
    team: i64,
) -> Result<TableState> {
    let (revision, shop_revision, settings) = settings(conn, game).await?;
    let role = role(game, team);
    let rows: Vec<(i64, String, String, String, String, String)> = sqlx::query_as(
        "SELECT i.id, i.acquired_via, i.vars_json, d.pack_id, d.definition_json, c.location
         FROM game_card_instances i JOIN game_card_copies c ON c.id = i.copy_id
         JOIN game_cards d ON d.id = c.game_card_id
         WHERE i.game_id = ? AND i.team_id = ? AND i.closed_at IS NULL ORDER BY i.id",
    )
    .bind(game.id)
    .bind(team)
    .fetch_all(&mut *conn)
    .await?;
    let approvals: Vec<(i64, String)> = sqlx::query_as(
        "SELECT a.instance_id, a.checkpoint_id FROM checkpoint_approvals a
         JOIN game_card_instances i ON i.id = a.instance_id
         WHERE i.game_id = ? AND i.team_id = ? AND i.closed_at IS NULL",
    )
    .bind(game.id)
    .bind(team)
    .fetch_all(&mut *conn)
    .await?;
    // The latest attempt at each step of a card in the hand, ignoring
    // attempts cancelled by a Mark complete.
    let attempts: Vec<AttemptRow> = sqlx::query_as(
        "SELECT s.id, s.instance_id, s.checkpoint_id, s.status, s.reason, s.decided_by, s.appeal_until
         FROM submissions s JOIN game_card_instances i ON i.id = s.instance_id
         WHERE i.game_id = ? AND i.team_id = ? AND i.closed_at IS NULL
         AND s.id = (SELECT MAX(l.id) FROM submissions l WHERE l.instance_id = s.instance_id
                     AND l.checkpoint_id = s.checkpoint_id AND l.status <> 'cancelled')",
    )
    .bind(game.id)
    .bind(team)
    .fetch_all(&mut *conn)
    .await?;
    let effects: Vec<EffectRow> = sqlx::query_as(
        "SELECT e.id, e.card_instance_id, e.kind, e.effect_type, e.label, e.duration_secs,
                e.remaining_secs, e.started_at, e.created_at, e.awaiting_notice, e.params_json, e.source_team_id,
                (SELECT d.definition_json FROM game_card_instances p
                 JOIN game_card_copies c ON c.id = p.copy_id JOIN game_cards d ON d.id = c.game_card_id
                 WHERE p.id = e.source_instance_id) AS source_json
         FROM timed_effects e JOIN game_card_instances i ON i.id = e.card_instance_id
         WHERE e.game_id = ? AND e.status = 'active' AND i.team_id = ? AND i.closed_at IS NULL
         ORDER BY e.id",
    )
    .bind(game.id)
    .bind(team)
    .fetch_all(&mut *conn)
    .await?;
    let missed = missed(conn, game.id, team).await?;
    let blocked: Vec<(String,)> = sqlx::query_as(
        "SELECT effect_type FROM timed_effects WHERE game_id = ? AND target_team_id = ?
         AND status = 'active' AND effect_type IN (?, ?)",
    )
    .bind(game.id)
    .bind(team)
    .bind(effect::LETHARGY)
    .bind(effect::BLOCKER)
    .fetch_all(&mut *conn)
    .await?;
    let blockers = blocked.iter().filter(|(t,)| t == effect::BLOCKER).count() as u32;

    let now = unix_now();
    let waits = Waits::load(conn, game, team, now).await?;
    let mut game_sectors: Option<Vec<crate::models::Sector>> = None;
    let mut held = Vec::new();
    let mut cards = Vec::with_capacity(rows.len());
    for (id, via, vars, pack_id, json, location) in rows {
        let card: CardDef = serde_json::from_str(&json)?;
        let vars_map: BTreeMap<String, String> = serde_json::from_str(&vars)?;
        // A standing card is in every hand, so it fills no slot.
        if location == "held" && !card.standing {
            held.push(card.kind);
        }
        let mine: Vec<&EffectRow> = effects.iter().filter(|e| e.instance == id).collect();
        let seal = seal(&card, &mine)?;
        let mut status = CardStatus::for_card(&card, seal, |checkpoint| {
            approvals.iter().any(|(i, c)| *i == id && c == checkpoint)
        });
        status.in_play = in_play(&mine)?;
        status.missed = missed.get(&id).filter(|_| status.seal.is_none()).cloned();
        let active_deadline = mine
            .iter()
            .rev()
            .find(|e| e.effect_type == effect::DEADLINE);
        let spots = crate::server::map_indicators::card_gps_targets(&card, &vars_map);
        let open_spot = spots.into_iter().enumerate().find(|(_, target)| {
            if !card.checkpoints.is_empty() && target.checkpoint_id == SINGLE_STEP_CHECKPOINT {
                return false;
            }
            status.checkpoint(&target.checkpoint_id) != CheckpointState::Approved
        });
        if let Some((idx, target)) = open_spot {
            let sectors_list = match game_sectors.as_deref() {
                Some(list) => list,
                None => {
                    let loaded = crate::server::sectors::list(conn, game.id)
                        .await
                        .map_err(ServerFnError::new)?;
                    game_sectors.insert(loaded).as_slice()
                }
            };
            let sector = crate::server::sectors::on_top(sectors_list, target.pos)
                .map(|s| s.name.clone());
            let (indicator_id, indicator_expires_at) = active_deadline
                .and_then(|row| {
                    let exp = crate::server::map_indicators::target_spot_expires_at(
                        row.duration_secs,
                        row.remaining_secs,
                        row.started_at,
                        row.created_at,
                        card.map_indicator_secs.map(i64::from),
                        now,
                    )?;
                    Some((Some(format!("target-{}-{idx}", row.id)), exp))
                })
                .unwrap_or((None, None));
            status.destination = Some(CardDestination {
                sector,
                radius_m: target.radius_m,
                indicator_id,
                indicator_expires_at,
            });
        }
        if location == "held" && card.kind.is_played() {
            status.blocked = waits.blocked(&card);
            status.team_waits = waits.by_team(&card);
        }
        for attempt in attempts.iter().filter(|a| a.instance_id == id) {
            let stage = match attempt.status.as_str() {
                "pending" => AttemptStage::Checking,
                "needs_review" => AttemptStage::WithGamemaster,
                "appealed" => AttemptStage::Appealed,
                "rejected" => AttemptStage::Rejected {
                    reason: attempt.reason.clone(),
                    // Only an automatic rejection can go to the Gamemaster.
                    appeal: matches!(attempt.decided_by.as_deref(), Some("ai" | "gps"))
                        && card
                            .verify_step(&attempt.checkpoint_id)
                            .is_some_and(|v| v.allow_appeal),
                },
                // A standing card stays in the hand, and its last play's
                // outcome with it.
                "approved" if card.proof_to_play() => AttemptStage::Approved {
                    note: attempt.reason.clone(),
                },
                _ => continue,
            };
            status.attempts.insert(
                attempt.checkpoint_id.clone(),
                Attempt {
                    submission_id: attempt.id,
                    stage,
                },
            );
        }
        // Proof sent in time holds a deadline until it's turned down (see
        // `end::may_run_out`), and late proof is refused, so any in flight
        // holds it. The clock still counts for steps that haven't been sent.
        let sent = |step: &str| status.attempt(step).is_some_and(|a| a.stage.in_flight());
        let all_sent = match card.checkpoints.as_slice() {
            [] => sent(SINGLE_STEP_CHECKPOINT),
            steps => steps
                .iter()
                .all(|s| sent(&s.id) || status.checkpoint(&s.id) == CheckpointState::Approved),
        };
        let deadline = mine
            .iter()
            .any(|e| matches!(e.effect_type.as_str(), effect::DEADLINE | effect::ASSIGNED));
        if let Some(seal) = status.seal.as_mut().filter(|_| deadline) {
            if all_sent && matches!(seal.countdown, Countdown::Running { .. } | Countdown::Paused { .. }) {
                seal.countdown = Countdown::AwaitingVerdict;
            }
            seal.appeal_until = attempts.iter().filter(|a| a.instance_id == id).filter_map(|a| a.appeal_until).max();
        }
        cards.push(TableCard {
            instance_id: id,
            face: CardFace::new(pack_id, card, vars_map),
            acquired_via: acquired_via(&via)?,
            status,
        });
    }
    cards.extend(super::intel::returned(conn, game.id, team).await?);

    let stock: Vec<(String, i64)> = sqlx::query_as(
        "SELECT kind, count(*) FROM game_card_copies
         WHERE game_id = ? AND location IN ('deck', 'discard') GROUP BY kind",
    )
    .bind(game.id)
    .fetch_all(&mut *conn)
    .await?;
    // The discard pile is reshuffled as soon as the deck runs out, so it counts.
    let left = |kind: CardKind| stock.iter().find(|s| s.0 == kind.id).map_or(0, |s| s.1 as u32);
    let lethargic = blocked.iter().any(|(t,)| t == effect::LETHARGY);
    let mut supplies = Vec::new();
    for set in settings.cards {
        let kind = set.kind;
        let blockers = if blocked_kind() == Some(kind) { blockers } else { 0 };
        supplies.push(Supply {
            kind,
            held: held.iter().filter(|&&k| k == kind).count() as u32 + blockers,
            limit: set.hand_limit.map(|n| n.max(0) as u32),
            left: kind.runs_out().then(|| left(kind)),
            discard_fee: set.fee(),
            blocked: lethargic && kind.is_helpful(),
            offers: match kind.is_sold() {
                true => offers(conn, game.id, kind, role).await?,
                false => Vec::new(),
            },
            odds: set.odds,
        });
    }

    Ok(TableState {
        revision,
        shop_revision,
        cards,
        supplies,
        claim_lock: open_lock_row(conn, game.id, team).await?.map(|(id, lock)| ClaimLock {
            id,
            instance_id: match lock {
                Lock::Pending => None,
                Lock::Picked(id) => Some(id),
            },
        }),
        claim_blocked_by: claim_block(conn, game.id, team).await?.and_then(|(id, _)| id),
    })
}

/// An active effect on a card in the hand.
#[derive(sqlx::FromRow)]
struct EffectRow {
    id: i64,
    #[sqlx(rename = "card_instance_id")]
    instance: i64,
    kind: TimedEffectKind,
    effect_type: String,
    label: String,
    duration_secs: i64,
    remaining_secs: i64,
    started_at: Option<i64>,
    created_at: i64,
    awaiting_notice: bool,
    params_json: String,
    /// Who played it: nobody, for a backfire.
    source_team_id: Option<i64>,
    /// The played card's definition, when it isn't the card this sits on.
    source_json: Option<String>,
}

impl EffectRow {
    fn countdown(&self) -> Countdown {
        Countdown::of_effect(self.duration_secs, self.remaining_secs, self.started_at, self.awaiting_notice)
    }
}

/// The seal on a card in play: its deadline if it has one, else its first
/// effect. A charge's cooldown is the card's next press, not its seal.
fn seal(card: &CardDef, effects: &[&EffectRow]) -> Result<Option<Seal>> {
    let Some(primary) = effects
        .iter()
        .filter(|e| e.effect_type != effect::CHARGE_COOLDOWN)
        .min_by_key(|e| match e.effect_type.as_str() {
            effect::ASSIGNED | effect::DEADLINE => 0,
            _ => 1,
        })
    else {
        return Ok(None);
    };
    // Only while it runs: a pause forgets that they crossed.
    if primary.effect_type == "stranded" && primary.started_at.is_some() {
        if let Some(ends_at) = effect::params::<effect::RoadRule>(&primary.params_json)?.back_by {
            return Ok(Some(Seal::new(SealKind::GetBack, Countdown::Running { ends_at })));
        }
    }
    let kind = match primary.effect_type.as_str() {
        effect::ASSIGNED => SealKind::Assigned {
            by: primary.label.clone(),
            backfired: primary.source_team_id.is_none(),
            cost: match &primary.source_json {
                Some(json) => {
                    let (secs, cash) = serde_json::from_str::<CardDef>(json)?.cost_of_missing();
                    cost_text(secs, cash)
                }
                None => None,
            },
        },
        effect::DEADLINE if !card.kind.hostile => SealKind::Deadline,
        _ if primary.kind == TimedEffectKind::Helpful => SealKind::Benefit,
        _ => SealKind::Hostile,
    };
    Ok(Some(Seal::new(kind, primary.countdown())))
}

/// Time and cash lost, as a player reads it: "5 min", "$20", "5 min and $20".
fn cost_text(secs: i64, cash: i64) -> Option<String> {
    match (secs, cash) {
        (0, 0) => None,
        (secs, 0) => Some(short(secs)),
        (0, cash) => Some(format!("${cash}")),
        (secs, cash) => Some(format!("{} and ${cash}", short(secs))),
    }
}

/// The team's cards whose last forced deadline ran out, and what that
/// took from the team: the penalties the card that forced it wrote as it ended, which
/// are never more than the team had.
async fn missed(conn: &mut SqliteConnection, game: i64, team: i64) -> Result<BTreeMap<i64, Missed>> {
    let rows: Vec<(i64, String, i64, i64)> = sqlx::query_as(
        "WITH last AS (
             SELECT max(e.id) AS id FROM timed_effects e JOIN game_card_instances i ON i.id = e.card_instance_id
             WHERE e.game_id = ? AND i.team_id = ? AND i.closed_at IS NULL AND e.effect_type = ?
             GROUP BY e.card_instance_id
         ), lost AS (
             SELECT e.id, l.currency, -sum(l.delta) AS amount FROM last JOIN timed_effects e ON e.id = last.id
             JOIN team_ledger l ON l.team_id = e.target_team_id AND l.source_type IN (SELECT value FROM json_each(?))
                 AND l.source_id = e.source_instance_id AND l.created_at = e.ended_at AND l.delta < 0
             GROUP BY e.id, l.currency
         )
         SELECT e.card_instance_id, e.label,
             coalesce((SELECT amount FROM lost WHERE lost.id = e.id AND currency = 'time_secs'), 0),
             coalesce((SELECT amount FROM lost WHERE lost.id = e.id AND currency = 'cash'), 0)
         FROM last JOIN timed_effects e ON e.id = last.id WHERE e.status = 'expired'",
    )
    .bind(game)
    .bind(team)
    .bind(effect::ASSIGNED)
    .bind(kinds_like(CardType::is_played))
    .fetch_all(conn)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(card, by, secs, cash)| (card, Missed { by, lost: cost_text(secs, cash) }))
        .collect())
}

/// What the holder can still do with a card in play.
fn in_play(effects: &[&EffectRow]) -> Result<Option<InPlay>> {
    for e in effects {
        match e.effect_type.as_str() {
            effect::BEARING => return Ok(Some(InPlay::Bearing)),
            effect::BLOCKER => {
                let blocker: effect::Blocker = effect::params(&e.params_json)?;
                return Ok(Some(InPlay::Blocker {
                    cost: blocker.remove_cost_cash,
                }));
            }
            effect::HOTTER_COLDER => {
                let Ok(charges) = serde_json::from_str::<effect::Charges>(&e.params_json) else {
                    continue;
                };
                let next = effects
                    .iter()
                    .find(|c| c.effect_type == effect::CHARGE_COOLDOWN)
                    .map(|c| c.countdown());
                return Ok(Some(InPlay::Charges {
                    used: charges.used,
                    total: charges.total,
                    next,
                    heats: charges.heats,
                    said: charges.said,
                }));
            }
            _ => {}
        }
    }
    Ok(None)
}

/// The shop's rarity and risk bands for `spend` against the cards of `kind` a
/// draw could actually give right now.
pub async fn mystery_preview(
    conn: &mut SqliteConnection,
    game: &GameSession,
    team: i64,
    kind: CardKind,
    spend: i64,
) -> Result<OddsQuote> {
    let (_, shop_revision, settings) = settings(conn, game).await?;
    // A draw reshuffles the discard pile only once the deck is empty.
    let rows: Vec<(String, u32)> = sqlx::query_as(concat!(
        "SELECT d.definition_json, count(*) FROM game_card_copies c
         JOIN game_cards d ON d.id = c.game_card_id
         WHERE c.game_id = ? AND c.kind = ? AND ",
        in_draw_pile!(),
        " GROUP BY d.id ORDER BY d.id"
    ))
    .bind(game.id)
    .bind(&kind.id)
    .fetch_all(&mut *conn)
    .await?;
    let cards = rows
        .into_iter()
        .map(|(json, n)| Ok((serde_json::from_str::<CardDef>(&json)?, n)))
        .collect::<Result<Vec<_>>>()?;
    let deck = cards
        .iter()
        .map(|(card, n)| DeckEntry {
            key: (),
            card,
            copies_left: *n,
            // Only the draw asks: the quote never lets on that nothing can.
            can_hit_buyer: true,
        })
        .collect::<Vec<_>>();
    Ok(OddsQuote {
        team_id: team,
        kind,
        spend,
        revision: shop_revision,
        odds: settings.of(kind).odds.and_then(|odds| odds.preview(kind, spend, &deck)),
    })
}

fn role(game: &GameSession, team: i64) -> TeamRole {
    if game.hunted_team_id == Some(team) {
        TeamRole::Hunted
    } else {
        TeamRole::Hunter
    }
}

/// The table's settings and the game-wide card revision, read together.
async fn settings(
    conn: &mut SqliteConnection,
    game: &GameSession,
) -> Result<(u64, u64, crate::models::GameSettings)> {
    let (revision, shop_revision): (i64, i64) =
        sqlx::query_as("SELECT card_revision, shop_revision FROM game_sessions WHERE id = ?")
            .bind(game.id)
            .fetch_one(&mut *conn)
            .await?;
    let (settings, ..) = games::settings::load(conn, game).await?;
    Ok((revision as u64, shop_revision as u64, settings))
}

/// Cards of `kind` the team's current role can buy, by snapshot row ID.
async fn offers(
    conn: &mut SqliteConnection,
    game: i64,
    kind: CardKind,
    role: TeamRole,
) -> Result<Vec<ShopOffer>> {
    let rows: Vec<(i64, String, String)> = sqlx::query_as(
        "SELECT id, pack_id, definition_json FROM game_cards
         WHERE game_id = ? AND kind = ? ORDER BY pack_id, id",
    )
    .bind(game)
    .bind(&kind.id)
    .fetch_all(conn)
    .await?;
    let mut offers = Vec::new();
    for (id, pack_id, json) in rows {
        let card: CardDef = serde_json::from_str(&json)?;
        let Some(price) = card.economy.as_ref().and_then(|e| e.cost_cash) else {
            continue;
        };
        if card.usable_by(role) {
            offers.push(ShopOffer {
                card_id: id.to_string(),
                face: CardFace::new(pack_id, card, BTreeMap::new()),
                price,
            });
        }
    }
    Ok(offers)
}

fn acquired_via(raw: &str) -> Result<AcquiredVia> {
    Ok(match raw {
        "deal" => AcquiredVia::Deal,
        "draw" => AcquiredVia::Draw,
        "reward" => AcquiredVia::Reward,
        "shop" => AcquiredVia::Shop,
        "backfire" => AcquiredVia::Backfire,
        "gm" => AcquiredVia::Gm,
        "incoming" => AcquiredVia::Incoming,
        other => return Err(ServerFnError::new(format!("Unknown acquisition '{other}'"))),
    })
}

/// The unredacted definitions behind a team's open cards, GM notes included.
/// Only the Gamemaster's table reads these.
pub async fn definitions(
    conn: &mut SqliteConnection,
    game: i64,
    team: i64,
) -> Result<BTreeMap<InstanceId, CardDef>> {
    let rows: Vec<(i64, String)> = sqlx::query_as(
        "SELECT i.id, d.definition_json FROM game_card_instances i
         JOIN game_card_copies c ON c.id = i.copy_id JOIN game_cards d ON d.id = c.game_card_id
         WHERE i.game_id = ? AND i.team_id = ? AND i.closed_at IS NULL",
    )
    .bind(game)
    .bind(team)
    .fetch_all(conn)
    .await?;
    rows.into_iter()
        .map(|(id, json)| Ok((id, serde_json::from_str(&json)?)))
        .collect()
}

/// Every card in a game's snapshot, with how many copies are free to draw, so
/// the Gamemaster can pick one to grant.
pub async fn game_cards(conn: &mut SqliteConnection, game: i64) -> Result<Vec<GameCard>> {
    // Only the draw pile counts: a grant takes from it like a draw does.
    let rows: Vec<(i64, String, String, u32)> = sqlx::query_as(concat!(
        "SELECT d.id, d.pack_id, d.definition_json,
                (SELECT count(*) FROM game_card_copies c WHERE c.game_card_id = d.id AND ",
        in_draw_pile!(),
        ") FROM game_cards d WHERE d.game_id = ? AND NOT d.standing ORDER BY d.pack_id, d.id"
    ))
    .bind(game)
    .fetch_all(conn)
    .await?;
    let mut cards = rows
        .into_iter()
        .map(|(game_card_id, pack_id, json, available)| {
            Ok(GameCard {
                game_card_id,
                pack_id,
                card: serde_json::from_str(&json)?,
                available,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    cards.sort_by_key(|c| c.card.kind);
    Ok(cards)
}

/// Backfires still in effect across the game, oldest first, so the
/// Gamemaster can see who is suffering their own card.
pub async fn backfires(conn: &mut SqliteConnection, game: i64) -> Result<Vec<BackfireAlert>> {
    let rows: Vec<(i64, i64, String)> = sqlx::query_as(
        "SELECT i.team_id, i.id, d.definition_json FROM game_card_instances i
         JOIN game_card_copies c ON c.id = i.copy_id JOIN game_cards d ON d.id = c.game_card_id
         WHERE i.game_id = ? AND i.acquired_via = 'backfire' AND i.closed_at IS NULL
         ORDER BY i.id",
    )
    .bind(game)
    .fetch_all(conn)
    .await?;
    rows.into_iter()
        .map(|(team_id, instance_id, json)| {
            let card: CardDef = serde_json::from_str(&json)?;
            Ok(BackfireAlert {
                team_id,
                instance_id,
                title: card.title,
            })
        })
        .collect()
}
