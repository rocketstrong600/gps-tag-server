-- no-transaction
-- A standing card is now a plain switch: the card is in every hand, or in
-- the deck. 20261222090000_standing_cards.sql stored the name of a rule
-- ('photo_tag'), and the code held what that rule did. Those things are card
-- fields now, so a game's photo tag card gets them here and plays as before:
-- the swipe says "Tag", it waits out tag immunity, and it lands only if its
-- photo is approved within 2 minutes.
--
-- SQLite can't change a column's CHECK in place, so game_cards is rebuilt
-- with foreign keys off, outside sqlx's transaction, as
-- 20261221090000_card_play.sql explains. Everything is in one transaction,
-- and a second run finds nothing left to convert, so running this again
-- after an upgrade is cut off comes out the same.
PRAGMA foreign_keys = OFF;
BEGIN;

-- The trigger names game_cards, and would stop the rename from validating
-- while the table is missing.
DROP TRIGGER settle_active_card;

CREATE TABLE game_cards_new (
    id INTEGER PRIMARY KEY,
    game_id INTEGER NOT NULL REFERENCES game_sessions(id) ON DELETE CASCADE,
    pack_id TEXT NOT NULL,
    card_key TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('challenge', 'curse', 'powerup')),
    category TEXT NOT NULL,
    channel_key TEXT,
    -- Only curses have a rarity.
    rarity INTEGER CHECK (rarity IS NULL OR rarity BETWEEN 1 AND 100),
    can_backfire BOOLEAN NOT NULL DEFAULT 1,
    copies INTEGER NOT NULL DEFAULT 1 CHECK (copies >= 1),
    template_key TEXT NOT NULL,
    definition_json TEXT NOT NULL,
    -- Every team holds the card all game, and it has no copies in the deck.
    -- Only curses stand.
    standing BOOLEAN NOT NULL DEFAULT 0 CHECK (standing IN (0, 1) AND (standing = 0 OR kind = 'curse')),
    UNIQUE (game_id, pack_id, card_key),
    UNIQUE (game_id, id, kind),
    CHECK (kind <> 'curse' OR rarity IS NOT NULL OR standing = 1)
);
INSERT INTO game_cards_new
    (id, game_id, pack_id, card_key, kind, category, channel_key, rarity,
     can_backfire, copies, template_key, definition_json, standing)
SELECT id, game_id, pack_id, card_key, kind, category, channel_key, rarity,
       can_backfire, copies, template_key,
       CASE WHEN json_extract(definition_json, '$.standing') = 'photo_tag' THEN json_set(definition_json,
                '$.standing', json('true'),
                '$.play_verb', 'Tag',
                '$.targeting.not_during_tag_immunity', json('true'),
                '$.verify.lands_within_secs', 120)
            ELSE definition_json END,
       -- 'photo_tag' before, 0 or 1 on a second run.
       CASE WHEN standing IS NULL OR standing IN (0, '0') THEN 0 ELSE 1 END
FROM game_cards;
DROP TABLE game_cards;
ALTER TABLE game_cards_new RENAME TO game_cards;

CREATE INDEX idx_game_cards_game_kind ON game_cards(game_id, kind);

-- As 20261222090001_standing_cards_rules.sql left it, reading the flag.
CREATE TRIGGER settle_active_card
AFTER UPDATE OF status ON timed_effects
WHEN OLD.status = 'active' AND NEW.status <> 'active' AND NEW.card_instance_id IS NOT NULL
 AND NOT EXISTS (SELECT 1 FROM timed_effects WHERE card_instance_id = NEW.card_instance_id AND status = 'active')
 AND EXISTS (SELECT 1 FROM game_card_instances i JOIN game_card_copies c ON c.id = i.copy_id
             WHERE i.id = NEW.card_instance_id AND i.closed_at IS NULL AND c.location = 'active')
BEGIN
    UPDATE game_card_copies SET location = CASE
        WHEN kind = 'powerup' OR EXISTS (
            SELECT 1 FROM game_cards g
            WHERE g.id = game_card_copies.game_card_id AND g.standing = 1
        ) THEN 'spent' ELSE 'discard' END
    WHERE id = (SELECT copy_id FROM game_card_instances WHERE id = NEW.card_instance_id);
    UPDATE game_card_instances SET closed_at = max(acquired_at, coalesce(NEW.ended_at, unixepoch())),
        closed_reason = CASE WHEN NEW.status = 'expired' THEN 'expired' ELSE 'removed' END
    WHERE id = NEW.card_instance_id;
    UPDATE game_sessions SET card_revision = card_revision + 1 WHERE id = NEW.game_id;
END;

COMMIT;
PRAGMA foreign_keys = ON;
