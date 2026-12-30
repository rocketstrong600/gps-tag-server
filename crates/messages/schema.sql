-- The table Messages reads and writes, after Flow's. A game copies this into
-- its first migration and adds its own beside it.

CREATE TABLE comms_queue (
    id INTEGER PRIMARY KEY,
    game_id INTEGER REFERENCES game_sessions(id) ON DELETE CASCADE,
    -- The call nobody answered, for the text sent instead.
    parent_id INTEGER UNIQUE REFERENCES comms_queue(id) ON DELETE CASCADE,
    -- Who it's to, when it's to a player and not just a number.
    player_id INTEGER REFERENCES players(id) ON DELETE CASCADE,
    -- 'verify' for a sign-up code, 'team_message' for the Gamemaster's text to
    -- a team, or the game's own word.
    purpose TEXT,
    expires_at INTEGER,
    channel TEXT NOT NULL CHECK (channel IN ('sms', 'call')),
    to_number TEXT NOT NULL,
    -- The text, or the name of the voice clip. A sign-up code isn't copied here.
    body TEXT NOT NULL,
    fallback_sms TEXT,
    status TEXT NOT NULL DEFAULT 'pending'
        CHECK (status IN ('pending', 'sending', 'sent', 'failed')),
    attempts INTEGER NOT NULL DEFAULT 0,
    max_attempts INTEGER NOT NULL DEFAULT 3,
    next_attempt_at INTEGER NOT NULL DEFAULT (unixepoch()),
    created_at INTEGER NOT NULL DEFAULT (unixepoch()),
    sent_at INTEGER,
    last_error TEXT,
    -- The timer the message tells its team about.
    effect_id INTEGER REFERENCES timed_effects(id) ON DELETE SET NULL
);
CREATE INDEX idx_comms_queue_pending ON comms_queue(status, next_attempt_at);
CREATE INDEX idx_comms_queue_effect ON comms_queue(effect_id) WHERE effect_id IS NOT NULL;
