CREATE TABLE game_sessions (
    id INTEGER PRIMARY KEY,
    game_name TEXT NOT NULL,
    is_active BOOLEAN NOT NULL DEFAULT 0,
    status TEXT NOT NULL DEFAULT 'setup'
        CHECK (status IN ('setup', 'running', 'paused', 'completed')),
    team_alloc_rule TEXT NOT NULL DEFAULT 'user'
        CHECK (team_alloc_rule IN ('user', 'admin', 'auto')),
    team_size_rule INTEGER DEFAULT 2 CHECK (team_size_rule IS NULL OR team_size_rule > 0),
    created_at INTEGER NOT NULL DEFAULT (unixepoch())  
);


CREATE UNIQUE INDEX idx_only_one_active_game
ON game_sessions(is_active)
WHERE is_active = 1;

CREATE TABLE teams (
    id INTEGER PRIMARY KEY,
    game_id INTEGER NOT NULL REFERENCES game_sessions(id) ON DELETE CASCADE,
    team_name TEXT NOT NULL,
    UNIQUE (game_id, team_name)
);

CREATE TABLE players (
    id INTEGER PRIMARY KEY,
    game_id INTEGER NOT NULL REFERENCES game_sessions(id) ON DELETE CASCADE,
    team_id INTEGER REFERENCES teams(id) ON DELETE SET NULL,
    player_name TEXT NOT NULL,
    phone_number TEXT NOT NULL,
    pin TEXT NOT NULL,
    confirmation_code TEXT,
    number_confirmed BOOLEAN NOT NULL DEFAULT 0,
    UNIQUE (game_id, player_name),
    UNIQUE (game_id, phone_number)h
);


CREATE TABLE auth_sessions (
    token TEXT PRIMARY KEY NOT NULL,
    player_id INTEGER REFERENCES players(id) ON DELETE CASCADE,
    is_admin BOOLEAN NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL DEFAULT (unixepoch())
);



CREATE INDEX idx_players_game_id ON players(game_id);
CREATE INDEX idx_team_game_id ON teams(game_id);
CREATE INDEX idx_players_team_id ON players(team_id);
CREATE INDEX idx_auth_sessions_player_id ON auth_sessions(player_id);
