-- The code a browser needs before it can sign up for a game or see which game is
-- on. A game made without one can't be joined.
ALTER TABLE game_sessions ADD COLUMN invite_code TEXT NOT NULL DEFAULT '';
UPDATE game_sessions SET invite_code = upper(hex(randomblob(5)));
