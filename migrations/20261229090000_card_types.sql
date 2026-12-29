-- no-transaction
-- The game's card types are named in card-types.toml now, so no table lists
-- them. A card says instead whether its copies run out: the triggers below
-- put a used copy that doesn't in with the spent ones, as they always have
-- for power-ups.
--
-- SQLite can't change a column's CHECK in place, so game_cards and
-- team_ledger are rebuilt with foreign keys off, outside sqlx's transaction,
-- as 20261221090000_card_play.sql explains. Everything is in one transaction,
-- and a second run ends the same, in case an upgrade is cut off after it.
PRAGMA foreign_keys = OFF;
BEGIN;

-- These name game_cards, and would stop the rename from validating while the
-- table is missing.
DROP TRIGGER settle_active_card;
DROP TRIGGER settle_source_card;
DROP TRIGGER IF EXISTS curse_stock_changed;
DROP TRIGGER IF EXISTS mystery_stock_changed;

CREATE TABLE game_cards_new (
    id INTEGER PRIMARY KEY,
    game_id INTEGER NOT NULL REFERENCES game_sessions(id) ON DELETE CASCADE,
    pack_id TEXT NOT NULL,
    card_key TEXT NOT NULL,
    -- The id of its type in card-types.toml.
    kind TEXT NOT NULL,
    category TEXT NOT NULL,
    channel_key TEXT,
    -- Only cards bought unseen have a rarity.
    rarity INTEGER CHECK (rarity IS NULL OR rarity BETWEEN 1 AND 100),
    can_backfire BOOLEAN NOT NULL DEFAULT 1,
    copies INTEGER NOT NULL DEFAULT 1 CHECK (copies >= 1),
    template_key TEXT NOT NULL,
    definition_json TEXT NOT NULL,
    -- Every team holds the card all game, and it has no copies in the deck.
    standing BOOLEAN NOT NULL DEFAULT 0 CHECK (standing IN (0, 1)),
    -- Its type never runs out: a copy is made as a team gets one.
    unlimited BOOLEAN NOT NULL DEFAULT 0 CHECK (unlimited IN (0, 1)),
    UNIQUE (game_id, pack_id, card_key),
    UNIQUE (game_id, id, kind)
);
INSERT INTO game_cards_new
    (id, game_id, pack_id, card_key, kind, category, channel_key, rarity,
     can_backfire, copies, template_key, definition_json, standing, unlimited)
SELECT id, game_id, pack_id, card_key, kind, category, channel_key, rarity,
       can_backfire, copies, template_key, definition_json, standing, kind = 'powerup'
FROM game_cards;
DROP TABLE game_cards;
ALTER TABLE game_cards_new RENAME TO game_cards;
CREATE INDEX idx_game_cards_game_kind ON game_cards(game_id, kind);

CREATE TABLE team_ledger_new (
    id INTEGER PRIMARY KEY,
    game_id INTEGER NOT NULL REFERENCES game_sessions(id) ON DELETE CASCADE,
    team_id INTEGER NOT NULL REFERENCES teams(id) ON DELETE CASCADE,
    currency TEXT NOT NULL CHECK (currency IN ('cash', 'time_secs')),
    delta INTEGER NOT NULL,
    reason TEXT NOT NULL,
    -- 'starting_cash', 'radar', 'shop', 'discard', 'admin', or the type of the
    -- card that did it.
    source_type TEXT NOT NULL,
    source_id INTEGER,
    created_at INTEGER NOT NULL DEFAULT (unixepoch())
);
INSERT INTO team_ledger_new (id, game_id, team_id, currency, delta, reason, source_type, source_id, created_at)
SELECT id, game_id, team_id, currency, delta, reason, source_type, source_id, created_at FROM team_ledger;
DROP TABLE team_ledger;
ALTER TABLE team_ledger_new RENAME TO team_ledger;
CREATE INDEX idx_team_ledger_game_time ON team_ledger(game_id, created_at DESC, id DESC);
CREATE INDEX idx_team_ledger_team ON team_ledger(game_id, team_id, currency);

-- As 20261224100000_passed_curse_copies.sql left them, reading the flag.
CREATE TRIGGER settle_active_card
AFTER UPDATE OF status ON timed_effects
WHEN OLD.status = 'active' AND NEW.status <> 'active' AND NEW.card_instance_id IS NOT NULL
 AND NOT EXISTS (SELECT 1 FROM timed_effects WHERE card_instance_id = NEW.card_instance_id AND status = 'active')
 AND EXISTS (SELECT 1 FROM game_card_instances i JOIN game_card_copies c ON c.id = i.copy_id
             WHERE i.id = NEW.card_instance_id AND i.closed_at IS NULL AND c.location = 'active')
BEGIN
    UPDATE game_card_copies SET location = CASE
        WHEN EXISTS (
            SELECT 1 FROM game_cards g
            WHERE g.id = game_card_copies.game_card_id AND (g.unlimited OR g.standing)
        ) THEN 'spent' ELSE 'discard' END
    WHERE id = (SELECT copy_id FROM game_card_instances WHERE id = NEW.card_instance_id)
     AND NOT EXISTS (SELECT 1 FROM timed_effects e JOIN game_card_instances i ON i.id = e.source_instance_id
                     WHERE e.status = 'active' AND i.copy_id = game_card_copies.id);
    UPDATE game_card_instances SET closed_at = max(acquired_at, coalesce(NEW.ended_at, unixepoch())),
        closed_reason = CASE WHEN NEW.status = 'expired' THEN 'expired' ELSE 'removed' END
    WHERE id = NEW.card_instance_id;
    UPDATE game_sessions SET card_revision = card_revision + 1 WHERE id = NEW.game_id;
END;

CREATE TRIGGER settle_source_card
AFTER UPDATE OF status ON timed_effects
WHEN OLD.status = 'active' AND NEW.status <> 'active' AND NEW.source_instance_id IS NOT NULL
 AND EXISTS (SELECT 1 FROM game_card_instances i JOIN game_card_copies c ON c.id = i.copy_id
             WHERE i.id = NEW.source_instance_id AND c.location = 'active')
 AND NOT EXISTS (SELECT 1 FROM game_card_instances i
             JOIN timed_effects e ON i.id IN (e.card_instance_id, e.source_instance_id)
             WHERE e.status = 'active'
             AND i.copy_id = (SELECT copy_id FROM game_card_instances WHERE id = NEW.source_instance_id))
BEGIN
    UPDATE game_card_copies SET location = CASE
        WHEN EXISTS (
            SELECT 1 FROM game_cards g
            WHERE g.id = game_card_copies.game_card_id AND (g.unlimited OR g.standing)
        ) THEN 'spent' ELSE 'discard' END
    WHERE id = (SELECT copy_id FROM game_card_instances WHERE id = NEW.source_instance_id);
    UPDATE game_sessions SET card_revision = card_revision + 1 WHERE id = NEW.game_id;
END;

-- Changes to another team's private hand do not invalidate a shop preview.
CREATE TRIGGER mystery_stock_changed
AFTER UPDATE OF location ON game_card_copies
WHEN OLD.location <> NEW.location
 AND EXISTS (SELECT 1 FROM game_cards g WHERE g.id = NEW.game_card_id AND g.rarity IS NOT NULL)
BEGIN
    UPDATE game_sessions SET shop_revision = shop_revision + 1 WHERE id = NEW.game_id;
END;

COMMIT;
PRAGMA foreign_keys = ON;
