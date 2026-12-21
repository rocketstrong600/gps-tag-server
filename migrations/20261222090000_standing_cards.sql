-- no-transaction
-- Standing cards, part 1 of 2. Part 2 is
-- 20261222090001_standing_cards_rules.sql.
--
-- Rebuilds game_cards with a standing column, for a card every team holds
-- all game (photo tag), and lets a standing curse go without a rarity, since
-- it's never in the Curse Shop. SQLite can't change a CHECK in place, so the
-- table is rebuilt with foreign keys off, outside sqlx's transaction, as
-- 20261221090000_card_play.sql explains. This file does only the rebuild, so
-- running it again after an upgrade is cut off comes out the same.
PRAGMA foreign_keys = OFF;
BEGIN;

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
    -- The card's StandingRule (e.g. 'photo_tag'): every team holds it and it
    -- has no copies in the deck. Only curses stand.
    standing TEXT CHECK (standing IS NULL OR kind = 'curse'),
    UNIQUE (game_id, pack_id, card_key),
    UNIQUE (game_id, id, kind),
    CHECK (kind <> 'curse' OR rarity IS NOT NULL OR standing IS NOT NULL)
);
INSERT INTO game_cards_new
    (id, game_id, pack_id, card_key, kind, category, channel_key, rarity,
     can_backfire, copies, template_key, definition_json)
SELECT id, game_id, pack_id, card_key, kind, category, channel_key, rarity,
       can_backfire, copies, template_key, definition_json
FROM game_cards;
DROP TABLE game_cards;
ALTER TABLE game_cards_new RENAME TO game_cards;

CREATE INDEX idx_game_cards_game_kind ON game_cards(game_id, kind);

COMMIT;
PRAGMA foreign_keys = ON;
