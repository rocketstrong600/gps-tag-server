-- What throwing away a curse costs, apart from the challenges' fee. Negative
-- turns it off for the game.
ALTER TABLE game_sessions ADD COLUMN curse_discard_fee INTEGER NOT NULL DEFAULT 20 CHECK (curse_discard_fee >= -1);
