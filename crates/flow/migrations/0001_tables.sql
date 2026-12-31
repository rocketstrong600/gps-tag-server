-- The tables Flow reads and writes.

CREATE TABLE game_sessions (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    game_name TEXT NOT NULL,
    is_active BOOLEAN NOT NULL DEFAULT 0,
    status TEXT NOT NULL DEFAULT 'setup'
        CHECK (status IN ('setup', 'running', 'paused', 'completed')),
    team_alloc_rule TEXT NOT NULL DEFAULT 'user'
        CHECK (team_alloc_rule IN ('user', 'admin', 'auto')),
    max_teams_rule INTEGER DEFAULT 2 CHECK (max_teams_rule IS NULL OR max_teams_rule > 0),
    spectator_code TEXT NOT NULL UNIQUE,
    -- What a browser needs before it can sign up for the game or see that it's on.
    -- A game made without one can't be joined.
    invite_code TEXT NOT NULL DEFAULT '',
    starting_cash INTEGER NOT NULL DEFAULT 0 CHECK (starting_cash >= 0),
    -- IANA zone for the game's clock. NULL = the server's own.
    time_zone TEXT,
    created_at INTEGER NOT NULL DEFAULT (unixepoch())
);

CREATE UNIQUE INDEX idx_only_one_active_game ON game_sessions(is_active) WHERE is_active = 1;

CREATE TABLE teams (
    id INTEGER PRIMARY KEY,
    game_id INTEGER NOT NULL REFERENCES game_sessions(id) ON DELETE CASCADE,
    team_name TEXT NOT NULL,
    -- One photo of who's on the team, and a small copy for players. The
    -- version goes up each time the photo or the line-up changes.
    photo_version INTEGER NOT NULL DEFAULT 0,
    photo_jpeg BLOB,
    photo_bubble BLOB,
    UNIQUE (game_id, team_name),
    UNIQUE (game_id, id)
);
CREATE INDEX idx_team_game_id ON teams(game_id);

CREATE TABLE players (
    id INTEGER PRIMARY KEY,
    game_id INTEGER NOT NULL REFERENCES game_sessions(id) ON DELETE CASCADE,
    team_id INTEGER REFERENCES teams(id) ON DELETE SET NULL,
    player_name TEXT NOT NULL,
    phone_number TEXT NOT NULL,
    pin TEXT NOT NULL,
    confirmation_code TEXT NOT NULL,
    number_confirmed BOOLEAN NOT NULL DEFAULT 0,
    last_code_sent_at INTEGER NOT NULL DEFAULT 0,
    code_expires_at INTEGER NOT NULL DEFAULT 0,
    failed_verify_attempts INTEGER NOT NULL DEFAULT 0,
    UNIQUE (game_id, player_name COLLATE NOCASE),
    UNIQUE (game_id, phone_number)
);
CREATE INDEX idx_players_game_id ON players(game_id);
CREATE INDEX idx_players_team_id ON players(team_id);

-- A different line-up needs a fresh photo, even if a phone was still
-- uploading when it changed. Once play starts keep the original reference.
CREATE TRIGGER team_photo_move AFTER UPDATE OF team_id, number_confirmed ON players
WHEN (OLD.team_id IS NOT NEW.team_id OR OLD.number_confirmed <> NEW.number_confirmed)
 AND EXISTS (SELECT 1 FROM game_sessions WHERE id = NEW.game_id AND status = 'setup')
BEGIN
    UPDATE teams SET photo_version = photo_version + 1, photo_jpeg = NULL, photo_bubble = NULL
    WHERE (id = OLD.team_id AND OLD.number_confirmed) OR (id = NEW.team_id AND NEW.number_confirmed);
END;
CREATE TRIGGER team_photo_leave AFTER DELETE ON players
WHEN OLD.number_confirmed AND EXISTS (SELECT 1 FROM game_sessions WHERE id = OLD.game_id AND status = 'setup')
BEGIN
    UPDATE teams SET photo_version = photo_version + 1, photo_jpeg = NULL, photo_bubble = NULL WHERE id = OLD.team_id;
END;
CREATE TRIGGER team_photo_join AFTER INSERT ON players
WHEN NEW.number_confirmed AND EXISTS (SELECT 1 FROM game_sessions WHERE id = NEW.game_id AND status = 'setup')
BEGIN
    UPDATE teams SET photo_version = photo_version + 1, photo_jpeg = NULL, photo_bubble = NULL WHERE id = NEW.team_id;
END;

CREATE TABLE auth_sessions (
    token TEXT PRIMARY KEY NOT NULL,
    player_id INTEGER REFERENCES players(id) ON DELETE CASCADE,
    is_admin BOOLEAN NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL DEFAULT (unixepoch())
);
CREATE INDEX idx_auth_sessions_player_id ON auth_sessions(player_id);

-- Every change to a team's cash or score.
CREATE TABLE team_ledger (
    id INTEGER PRIMARY KEY,
    game_id INTEGER NOT NULL REFERENCES game_sessions(id) ON DELETE CASCADE,
    team_id INTEGER NOT NULL REFERENCES teams(id) ON DELETE CASCADE,
    -- 'time_secs' is the score, whatever the game counts.
    currency TEXT NOT NULL CHECK (currency IN ('cash', 'time_secs')),
    delta INTEGER NOT NULL,
    reason TEXT NOT NULL,
    -- 'starting_cash', 'admin', or a word of the game's own.
    source_type TEXT NOT NULL,
    source_id INTEGER,
    created_at INTEGER NOT NULL DEFAULT (unixepoch())
);
CREATE INDEX idx_team_ledger_game_time ON team_ledger(game_id, created_at DESC, id DESC);
CREATE INDEX idx_team_ledger_team ON team_ledger(game_id, team_id, currency);

-- Anything with a clock on a team, or on everyone. It counts down only while
-- the game runs: `started_at` is when it last began to, with `remaining_secs`
-- left then.
CREATE TABLE timed_effects (
    id INTEGER PRIMARY KEY,
    game_id INTEGER NOT NULL REFERENCES game_sessions(id) ON DELETE CASCADE,
    -- What sort it is, and which of that sort: the game's own words.
    kind TEXT NOT NULL,
    effect_type TEXT NOT NULL,
    label TEXT NOT NULL,
    instructions TEXT,
    consequence TEXT,
    target_team_id INTEGER REFERENCES teams(id) ON DELETE CASCADE,
    source_team_id INTEGER REFERENCES teams(id) ON DELETE SET NULL,
    -- 0 for one that only ends when something ends it.
    duration_secs INTEGER NOT NULL CHECK (duration_secs >= 0),
    remaining_secs INTEGER NOT NULL CHECK (remaining_secs >= 0),
    started_at INTEGER,
    -- Its team hasn't been told of it yet, so its clock waits.
    awaiting_notice BOOLEAN NOT NULL DEFAULT 0 CHECK (awaiting_notice = 0 OR started_at IS NULL),
    status TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('active', 'expired', 'violated', 'cancelled')),
    created_at INTEGER NOT NULL DEFAULT (unixepoch()),
    ended_at INTEGER
);
CREATE INDEX idx_timed_effects_game_status ON timed_effects(game_id, status);
