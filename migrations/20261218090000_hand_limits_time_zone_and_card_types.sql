-- Per-game hand limits. Cards and rewards may push a hand past its limit; the team
-- then can't draw (or buy, for curses) that type until it is back below the limit.
ALTER TABLE game_sessions ADD COLUMN challenge_hand_limit INTEGER NOT NULL DEFAULT 5
    CHECK (challenge_hand_limit > 0);
ALTER TABLE game_sessions ADD COLUMN curse_hand_limit INTEGER NOT NULL DEFAULT 3
    CHECK (curse_hand_limit > 0);
-- NULL = no power-up limit.
ALTER TABLE game_sessions ADD COLUMN powerup_hand_limit INTEGER
    CHECK (powerup_hand_limit IS NULL OR powerup_hand_limit > 0);
-- IANA zone for the game's clock ({{current_time}}). NULL = Config.toml `time_zone`.
ALTER TABLE game_sessions ADD COLUMN time_zone TEXT;

-- End a channel's curses (and reset its cooldown) when The Box changes hands.
ALTER TABLE game_curse_channels ADD COLUMN clears_on_handoff BOOLEAN NOT NULL DEFAULT 0;
UPDATE game_curse_channels SET clears_on_handoff = 1 WHERE channel_key = 'box_movement';

-- Only curses have a rarity now. Rebuild game_cards so the column can be NULL
-- (nothing references game_cards, so the rebuild is self-contained).
CREATE TABLE game_cards_new (
    id INTEGER PRIMARY KEY,
    game_id INTEGER NOT NULL REFERENCES game_sessions(id) ON DELETE CASCADE,
    pack_id TEXT NOT NULL,
    card_key TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('challenge', 'curse', 'powerup')),
    category TEXT NOT NULL,
    channel_key TEXT,
    rarity INTEGER CHECK (rarity IS NULL OR rarity BETWEEN 1 AND 100),
    can_backfire BOOLEAN NOT NULL DEFAULT 1,
    copies INTEGER NOT NULL DEFAULT 1 CHECK (copies >= 1),
    template_key TEXT NOT NULL,
    definition_json TEXT NOT NULL,
    UNIQUE (game_id, pack_id, card_key),
    CHECK (kind <> 'curse' OR rarity IS NOT NULL)
);

INSERT INTO game_cards_new
    (id, game_id, pack_id, card_key, kind, category, channel_key,
     rarity, can_backfire, copies, template_key, definition_json)
SELECT id, game_id, pack_id, card_key, kind, category, channel_key,
       CASE WHEN kind = 'curse' THEN rarity END,
       can_backfire, copies, template_key, definition_json
FROM game_cards;

DROP TABLE game_cards;
ALTER TABLE game_cards_new RENAME TO game_cards;
CREATE INDEX idx_game_cards_game_kind ON game_cards(game_id, kind);
