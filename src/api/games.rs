use leptos::prelude::*;

pub use flow::api::games::*;

use crate::models::{AdminGameState, GameSession, GameSettings, TeamAllocRule};

#[cfg(feature = "ssr")]
use crate::{
    api::{
        auth::{is_admin_on, require_admin},
        boxes, db, events, srv_cfg,
    },
    card_packs::CardKind,
    models::{CardTypeSettings, FlowEvent, ServerEvent},
    server::{
        games::{game_on, generate_claim_code, settings as game_settings},
        cards::snapshot::seed_default_enabled_packs_tx,
    },
};
#[cfg(feature = "ssr")]
use card_studio::server::settings;
#[cfg(feature = "ssr")]
use flow::server::games::{create, NewGame, Own};

/// Create Game
#[server]
pub async fn create_game(
    game_name: String,
    team_alloc_rule: TeamAllocRule,
    max_teams_rule: Option<i64>,
    tag_immunity_secs: Option<i64>,
    starting_cash: Option<i64>,
) -> Result<GameSession, ServerFnError> {
    require_admin().await?;
    let cfg = srv_cfg()?;
    let new = NewGame {
        name: &game_name,
        team_alloc_rule,
        max_teams: max_teams_rule,
        starting_cash: starting_cash.unwrap_or(0),
        time_zone: &cfg.time_zone,
    };
    let claim_code = generate_claim_code();
    let own = [
        ("claim_code", Own::Text(&claim_code)),
        ("tag_immunity_secs", Own::Int(tag_immunity_secs.unwrap_or(0).max(0))),
    ];

    let mut tx = db()?.begin().await?;
    let id = create(&mut tx, new, &own).await?;
    settings::store(&mut tx, id, CardKind::all().map(CardTypeSettings::new)).await?;
    seed_default_enabled_packs_tx(&mut tx, id, &cfg.packs_dir).await?;
    let game = game_on(&mut *tx, id).await?.ok_or_else(|| ServerFnError::new("Game not found"))?;
    tx.commit().await?;

    events()?.emit_admins(FlowEvent::GameCreated { game_id: id });
    Ok(game)
}

#[server]
pub async fn get_admin_game(id: i64) -> Result<AdminGameState, ServerFnError> {
    let mut tx = db()?.begin().await?;
    if !is_admin_on(&mut *tx).await? {
        return Ok(AdminGameState::Unauthorized);
    }
    let Some(game) = game_on(&mut *tx, id).await? else {
        return Ok(AdminGameState::NotFound);
    };
    let (settings, spectator_code, claim_code) = game_settings::load(&mut tx, &game).await?;
    tx.commit().await?;

    Ok(AdminGameState::Authorized {
        game: Box::new(game),
        settings,
        spectator_code,
        claim_code,
    })
}

/// Rotate a game's rolling NFC claim code and push it to any connected boxes if active.
#[server]
pub async fn admin_rotate_claim_code(game_id: i64) -> Result<String, ServerFnError> {
    require_admin().await?;
    let pool = db()?;
    let new_code = generate_claim_code();

    let is_active: Option<bool> = sqlx::query_scalar(
        "UPDATE game_sessions
         SET claim_code = ?
         WHERE id = ?
         RETURNING is_active",
    )
    .bind(&new_code)
    .bind(game_id)
    .fetch_optional(&pool)
    .await?;

    let Some(is_active) = is_active else {
        return Err(ServerFnError::new("Game not found"));
    };

    if is_active {
        boxes()?.sync_claim_nfc_all(&new_code);
    }
    events()?.emit_game(game_id, ServerEvent::ClaimCodeChanged { game_id });
    Ok(new_code)
}

/// Update the GM's card and clock controls together, while the game is in setup.
#[server(input = leptos::server_fn::codec::Json)]
pub async fn admin_update_game_settings(
    game_id: i64,
    settings: GameSettings,
) -> Result<(), ServerFnError> {
    require_admin().await?;
    let active = game_settings::save(&db()?, game_id, settings, &srv_cfg()?.time_zone).await?;
    crate::api::app_state()?.flow.game_changed(game_id, active);
    Ok(())
}
