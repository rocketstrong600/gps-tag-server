//! Where a card's locations are, and how long a map may show them.
use std::collections::BTreeMap;

use flow::gps::Position;

use crate::schema::{CardDef, GpsRuleSpec, SINGLE_STEP_CHECKPOINT};

/// Visibility and expiry for an active GPS target spot on the live map and on
/// the received card's map-jump link. Returns `None` when hidden (`Some(0)`) or
/// expired; `Some(expires_at)` when visible.
pub fn target_spot_expires_at(
    duration_secs: i64,
    remaining_secs: i64,
    started_at: Option<i64>,
    created_at: i64,
    map_indicator_secs: Option<i64>,
    now: i64,
) -> Option<Option<i64>> {
    if map_indicator_secs == Some(0) || (duration_secs > 0 && remaining_secs <= 0) {
        return None;
    }
    let effect_exp = started_at.map(|s| s + remaining_secs);
    if effect_exp.is_some_and(|exp| exp <= now) {
        return None;
    }
    match map_indicator_secs {
        Some(secs) if secs > 0 => {
            if duration_secs == 0 {
                let cap = created_at + secs;
                return (cap > now).then_some(Some(cap));
            }
            // Preserve active time already spent before a pause so pausing
            // cannot resurrect an expired spot or reset its timer on resume.
            let spent_before_pause = (duration_secs - remaining_secs).max(0);
            let running = started_at.map_or(0, |s| (now - s).max(0));
            let ind_remaining = secs - (spent_before_pause + running);
            if ind_remaining <= 0 {
                return None;
            }
            match started_at {
                Some(_) => {
                    let cap = now + ind_remaining;
                    Some(Some(effect_exp.map_or(cap, |e| e.min(cap))))
                }
                None => Some(None),
            }
        }
        _ => Some(effect_exp),
    }
}

fn resolve_gps_spot(rule: &GpsRuleSpec, vars: &BTreeMap<String, String>) -> Option<(Position, f64)> {
    match rule {
        GpsRuleSpec::Point { lat, lon, radius_m } if radius_m.is_finite() && *radius_m > 0.0 => {
            let p = Position { lat: *lat, lon: *lon, accuracy_m: 0.0 };
            p.is_valid().then_some((p, *radius_m))
        }
        GpsRuleSpec::ChosenPoint { input, radius_m } if radius_m.is_finite() && *radius_m > 0.0 => {
            Position::parse_lat_lon(vars.get(input)?).map(|p| (p, *radius_m))
        }
        _ => None,
    }
}

/// Somewhere a card sends a team.
pub struct GpsTarget {
    /// The step it's for, and what that says.
    pub checkpoint_id: String,
    pub label: String,
    pub pos: Position,
    pub radius_m: f64,
}

/// Every location `card` asks for, with `vars` filled in.
pub fn card_gps_targets(card: &CardDef, vars: &BTreeMap<String, String>) -> Vec<GpsTarget> {
    let mut out = Vec::new();
    if let Some(rule) = card.verify.as_ref().and_then(|v| v.gps_rule.as_ref()) {
        if let Some((pos, radius_m)) = resolve_gps_spot(rule, vars) {
            out.push(GpsTarget {
                checkpoint_id: SINGLE_STEP_CHECKPOINT.to_string(),
                label: String::new(),
                pos,
                radius_m,
            });
        }
    }
    for cp in &card.checkpoints {
        if let Some(rule) = cp.verify.gps_rule.as_ref() {
            if let Some((pos, radius_m)) = resolve_gps_spot(rule, vars) {
                out.push(GpsTarget {
                    checkpoint_id: cp.id.clone(),
                    label: cp.label.clone(),
                    pos,
                    radius_m,
                });
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::target_spot_expires_at;

    #[test]
    fn target_spot_expiry_preserves_elapsed_time_across_pause_and_resume() {
        // 600s deadline with 120s timed map indicator, started at t=1000.
        assert_eq!(target_spot_expires_at(600, 600, Some(1000), 1000, Some(120), 1050), Some(Some(1120)));
        // Paused after 50s active (remaining=550, started_at=None): stays visible with frozen clock.
        assert_eq!(target_spot_expires_at(600, 550, None, 1000, Some(120), 1500), Some(None));
        // Resumed at t=1500: only 70s left (expires at 1570, not 1620).
        assert_eq!(target_spot_expires_at(600, 550, Some(1500), 1000, Some(120), 1550), Some(Some(1570)));
        // Expired at t=1570.
        assert_eq!(target_spot_expires_at(600, 550, Some(1500), 1000, Some(120), 1570), None);
        // Paused again after 150s spent (remaining=450, started_at=None): stays hidden, never resurrects.
        assert_eq!(target_spot_expires_at(600, 450, None, 1000, Some(120), 1700), None);
        // Paused at 0s remaining (e.g. proof review / grace period) with longer indicator window: stays hidden.
        assert_eq!(target_spot_expires_at(60, 0, None, 1000, Some(120), 1700), None);
        assert_eq!(target_spot_expires_at(60, 0, None, 1000, None, 1700), None);
        // Open-clock effect (duration=0) caps from created_at.
        assert_eq!(target_spot_expires_at(0, 0, None, 1000, Some(120), 1050), Some(Some(1120)));
        assert_eq!(target_spot_expires_at(0, 0, None, 1000, Some(120), 1120), None);
    }
}
