-- What GPS Tag adds to the tables of its parts, which are made first.

ALTER TABLE game_sessions ADD COLUMN hunted_team_id INTEGER REFERENCES teams(id) ON DELETE SET NULL;
-- What The Box's tag is written with, for the team that takes it.
ALTER TABLE game_sessions ADD COLUMN claim_code TEXT NOT NULL DEFAULT '';
CREATE UNIQUE INDEX idx_game_sessions_claim_code ON game_sessions(claim_code);
ALTER TABLE game_sessions ADD COLUMN tag_immunity_secs INTEGER NOT NULL DEFAULT 0 CHECK (tag_immunity_secs >= 0);
-- Set when the game goes live, so a reactivated game doesn't show telemetry
-- from a game that ran in between.
ALTER TABLE game_sessions ADD COLUMN spectator_live_since INTEGER;

CREATE TRIGGER open_spectator_window
AFTER UPDATE OF is_active, status ON game_sessions
WHEN NEW.is_active = 1 AND NEW.status IN ('running', 'paused')
 AND (OLD.is_active = 0 OR OLD.status = 'setup')
BEGIN
    UPDATE game_sessions SET spectator_live_since = unixepoch() WHERE id = NEW.id;
END;

-- What a curse can target depends on who is Hunted.
CREATE TRIGGER curse_roles_changed
AFTER UPDATE OF hunted_team_id ON game_sessions
WHEN OLD.hunted_team_id IS NOT NEW.hunted_team_id
BEGIN
    UPDATE game_sessions SET shop_revision = shop_revision + 1 WHERE id = NEW.id;
END;

-- Each stretch of time a team held The Box, which is its score.
CREATE TABLE box_holds (
    id INTEGER PRIMARY KEY,
    game_id INTEGER NOT NULL REFERENCES game_sessions(id) ON DELETE CASCADE,
    team_id INTEGER NOT NULL REFERENCES teams(id) ON DELETE CASCADE,
    started_at INTEGER NOT NULL DEFAULT (unixepoch()),
    ended_at INTEGER CHECK (ended_at IS NULL OR ended_at >= started_at),
    start_reason TEXT NOT NULL
        CHECK (start_reason IN ('game_start', 'claim', 'resume', 'admin_override')),
    end_reason TEXT
        CHECK (end_reason IS NULL OR end_reason IN ('claimed', 'paused', 'completed', 'admin_override'))
);
CREATE UNIQUE INDEX idx_one_open_hold_per_game ON box_holds(game_id) WHERE ended_at IS NULL;
CREATE INDEX idx_box_holds_game_id ON box_holds(game_id);
CREATE INDEX idx_box_holds_team_id ON box_holds(team_id);

-- What each Box reported. It's stored and acknowledged first, then applied: a
-- violation's penalty runs once, in the same commit that sets `applied_at`, so
-- a restart in between can't lose it and a resent event can't charge it twice.
CREATE TABLE box_events (
    id INTEGER PRIMARY KEY,
    box_id TEXT NOT NULL,
    event_id TEXT NOT NULL,
    occurred_at_unix INTEGER NOT NULL,
    event_json TEXT NOT NULL,
    received_at INTEGER NOT NULL DEFAULT (unixepoch()),
    applied_at INTEGER,
    UNIQUE (box_id, event_id)
);
CREATE INDEX idx_box_events_box_time ON box_events(box_id, occurred_at_unix DESC);
CREATE INDEX idx_box_events_unapplied ON box_events(id) WHERE applied_at IS NULL;

-- The Boxes allowed to connect, by their Ed25519 public key (`box_proto::auth`).
-- The server keeps no Box secret: removing a row revokes that Box.
CREATE TABLE box_keys (
    box_id TEXT PRIMARY KEY,
    public_key TEXT NOT NULL UNIQUE,
    registered_at INTEGER NOT NULL DEFAULT (unixepoch())
);

-- The streets around The Box, for a curse against crossing one.
CREATE TABLE saved_roads (
    id INTEGER PRIMARY KEY,
    lat REAL NOT NULL,
    lon REAL NOT NULL,
    radius_m REAL NOT NULL,
    -- Each road as its points, [[lat, lon], ...].
    roads_json TEXT NOT NULL,
    saved_at INTEGER NOT NULL
);
