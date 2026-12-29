-- A game's numbers for its card types: a row for each, instead of columns for
-- challenges, curses and power-ups.
CREATE TABLE game_card_types (
    game_id INTEGER NOT NULL REFERENCES game_sessions(id) ON DELETE CASCADE,
    -- The type's id in card-types.toml.
    kind TEXT NOT NULL,
    -- Cards and rewards may push a hand past its limit; the team then can't
    -- draw or buy more until it's back below. NULL = no limit.
    hand_limit INTEGER CHECK (hand_limit IS NULL OR hand_limit > 0),
    -- How many each team is dealt as the game starts.
    starting INTEGER NOT NULL DEFAULT 0
        CHECK (starting >= 0 AND (hand_limit IS NULL OR starting <= hand_limit)),
    -- What throwing one away costs. -1 turns that off for the game, NULL means
    -- the type never can be.
    discard_fee INTEGER CHECK (discard_fee IS NULL OR discard_fee >= -1),
    -- What each spend is worth, for a type bought unseen (`rules::MysteryOdds`).
    odds_json TEXT CHECK (odds_json IS NULL OR (json_valid(odds_json) AND json_type(odds_json) = 'object')),
    PRIMARY KEY (game_id, kind)
);

INSERT INTO game_card_types (game_id, kind, hand_limit, starting, discard_fee, odds_json)
SELECT id, 'challenge', challenge_hand_limit, starting_challenges, challenge_discard_fee, NULL FROM game_sessions
UNION ALL
SELECT id, 'curse', curse_hand_limit, 0, curse_discard_fee,
       json_object('steps', json(curse_steps_json), 'rarity_sigma', curse_rarity_sigma) FROM game_sessions
UNION ALL
SELECT id, 'powerup', powerup_hand_limit, 0, NULL, NULL FROM game_sessions;

-- Its CHECK reads the challenge limit, so it goes first.
ALTER TABLE game_sessions DROP COLUMN starting_challenges;
ALTER TABLE game_sessions DROP COLUMN challenge_hand_limit;
ALTER TABLE game_sessions DROP COLUMN curse_hand_limit;
ALTER TABLE game_sessions DROP COLUMN powerup_hand_limit;
ALTER TABLE game_sessions DROP COLUMN challenge_discard_fee;
ALTER TABLE game_sessions DROP COLUMN curse_discard_fee;
ALTER TABLE game_sessions DROP COLUMN curse_rarity_sigma;
ALTER TABLE game_sessions DROP COLUMN curse_steps_json;

-- Only cards bought unseen have odds for a stock change to upset. A type added
-- since the game was made has no row yet, so it counts too. Changes to another
-- team's private hand do not invalidate a shop preview.
CREATE TRIGGER mystery_stock_changed
AFTER UPDATE OF location ON game_card_copies
WHEN OLD.location <> NEW.location
 AND NOT EXISTS (SELECT 1 FROM game_card_types t
                 WHERE t.game_id = NEW.game_id AND t.kind = NEW.kind AND t.odds_json IS NULL)
BEGIN
    UPDATE game_sessions SET shop_revision = shop_revision + 1 WHERE id = NEW.game_id;
END;
