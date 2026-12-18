CREATE TABLE game_sessions (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    game_name TEXT NOT NULL,
    is_active BOOLEAN NOT NULL DEFAULT 0,
    status TEXT NOT NULL DEFAULT 'setup'
        CHECK (status IN ('setup', 'running', 'paused', 'completed')),
    team_alloc_rule TEXT NOT NULL DEFAULT 'user'
        CHECK (team_alloc_rule IN ('user', 'admin', 'auto')),
    max_teams_rule INTEGER DEFAULT 2 CHECK (max_teams_rule IS NULL OR max_teams_rule > 0),
    hunted_team_id INTEGER REFERENCES teams(id) ON DELETE SET NULL,
    spectator_code TEXT NOT NULL UNIQUE,
    claim_code TEXT NOT NULL UNIQUE,
    tag_immunity_secs INTEGER NOT NULL DEFAULT 0 CHECK (tag_immunity_secs >= 0),
    photo_tag_freeze_secs INTEGER DEFAULT NULL
        CHECK (photo_tag_freeze_secs IS NULL OR photo_tag_freeze_secs > 0),
    starting_cash INTEGER NOT NULL DEFAULT 0 CHECK (starting_cash >= 0),
    -- Hand limits. Cards and rewards may push a hand past its limit; the team then
    -- can't draw (or buy, for curses) that type until it is back below the limit.
    challenge_hand_limit INTEGER NOT NULL DEFAULT 5 CHECK (challenge_hand_limit > 0),
    curse_hand_limit INTEGER NOT NULL DEFAULT 3 CHECK (curse_hand_limit > 0),
    -- NULL = no power-up limit.
    powerup_hand_limit INTEGER CHECK (powerup_hand_limit IS NULL OR powerup_hand_limit > 0),
    starting_challenges INTEGER NOT NULL DEFAULT 3
        CHECK (starting_challenges BETWEEN 0 AND challenge_hand_limit),
    -- A fee of -1 disables voluntary discards.
    challenge_discard_fee INTEGER NOT NULL DEFAULT 20 CHECK (challenge_discard_fee >= -1),
    min_curse_cost INTEGER NOT NULL DEFAULT 50 CHECK (min_curse_cost >= 0),
    curse_spend_scale INTEGER NOT NULL DEFAULT 100 CHECK (curse_spend_scale > 0),
    curse_rarity_floor REAL NOT NULL DEFAULT 20 CHECK (curse_rarity_floor BETWEEN 1 AND 100),
    curse_rarity_sigma REAL NOT NULL DEFAULT 22 CHECK (curse_rarity_sigma > 0),
    curse_backfire_base REAL NOT NULL DEFAULT 0.08 CHECK (curse_backfire_base BETWEEN 0 AND 1),
    curse_backfire_max REAL NOT NULL DEFAULT 0.70 CHECK (curse_backfire_max BETWEEN curse_backfire_base AND 1),
    curse_backfire_rate REAL NOT NULL DEFAULT 1 CHECK (curse_backfire_rate >= 0),
    -- Shared stock changes can invalidate every team's view of the table.
    card_revision INTEGER NOT NULL DEFAULT 0 CHECK (card_revision >= 0),
    -- IANA zone for the game's clock ({{current_time}}). NULL = Config.toml `time_zone`.
    time_zone TEXT,
    -- Set when the game goes live, so a reactivated game doesn't show telemetry
    -- from a game that ran in between.
    spectator_live_since INTEGER,
    created_at INTEGER NOT NULL DEFAULT (unixepoch())
);

CREATE TRIGGER open_spectator_window
AFTER UPDATE OF is_active, status ON game_sessions
WHEN NEW.is_active = 1 AND NEW.status IN ('running', 'paused')
 AND (OLD.is_active = 0 OR OLD.status = 'setup')
BEGIN
    UPDATE game_sessions SET spectator_live_since = unixepoch() WHERE id = NEW.id;
END;


CREATE UNIQUE INDEX idx_only_one_active_game
ON game_sessions(is_active)
WHERE is_active = 1;

CREATE TABLE teams (
    id INTEGER PRIMARY KEY,
    game_id INTEGER NOT NULL REFERENCES game_sessions(id) ON DELETE CASCADE,
    team_name TEXT NOT NULL,
    UNIQUE (game_id, team_name),
    UNIQUE (game_id, id)
);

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


CREATE TABLE auth_sessions (
    token TEXT PRIMARY KEY NOT NULL,
    player_id INTEGER REFERENCES players(id) ON DELETE CASCADE,
    is_admin BOOLEAN NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL DEFAULT (unixepoch())
);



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

CREATE UNIQUE INDEX idx_one_open_hold_per_game
ON box_holds(game_id)
WHERE ended_at IS NULL;

CREATE INDEX idx_players_game_id ON players(game_id);
CREATE INDEX idx_team_game_id ON teams(game_id);
CREATE INDEX idx_players_team_id ON players(team_id);
CREATE INDEX idx_auth_sessions_player_id ON auth_sessions(player_id);
CREATE INDEX idx_box_holds_game_id ON box_holds(game_id);
CREATE INDEX idx_box_holds_team_id ON box_holds(team_id);

CREATE TABLE comms_queue (
    id INTEGER PRIMARY KEY,
    game_id INTEGER REFERENCES game_sessions(id) ON DELETE CASCADE,
    parent_id INTEGER UNIQUE REFERENCES comms_queue(id) ON DELETE CASCADE,
    player_id INTEGER REFERENCES players(id) ON DELETE CASCADE,
    purpose TEXT,
    expires_at INTEGER,
    channel TEXT NOT NULL CHECK (channel IN ('sms', 'call')),
    to_number TEXT NOT NULL,
    body TEXT NOT NULL,
    fallback_sms TEXT,
    status TEXT NOT NULL DEFAULT 'pending'
        CHECK (status IN ('pending', 'sending', 'sent', 'failed')),
    attempts INTEGER NOT NULL DEFAULT 0,
    max_attempts INTEGER NOT NULL DEFAULT 3,
    next_attempt_at INTEGER NOT NULL DEFAULT (unixepoch()),
    created_at INTEGER NOT NULL DEFAULT (unixepoch()),
    sent_at INTEGER,
    last_error TEXT
);

CREATE INDEX idx_comms_queue_pending ON comms_queue(status, next_attempt_at);

CREATE TABLE box_events (
    id INTEGER PRIMARY KEY,
    box_id TEXT NOT NULL,
    event_id TEXT NOT NULL,
    occurred_at_unix INTEGER NOT NULL,
    event_json TEXT NOT NULL,
    received_at INTEGER NOT NULL DEFAULT (unixepoch()),
    UNIQUE (box_id, event_id)
);

CREATE INDEX idx_box_events_box_time ON box_events(box_id, occurred_at_unix DESC);

CREATE TABLE team_ledger (
    id INTEGER PRIMARY KEY,
    game_id INTEGER NOT NULL REFERENCES game_sessions(id) ON DELETE CASCADE,
    team_id INTEGER NOT NULL REFERENCES teams(id) ON DELETE CASCADE,
    currency TEXT NOT NULL CHECK (currency IN ('cash', 'time_secs')),
    delta INTEGER NOT NULL,
    reason TEXT NOT NULL,
    source_type TEXT NOT NULL
        CHECK (source_type IN ('starting_cash', 'challenge', 'curse', 'powerup', 'radar', 'shop', 'discard', 'admin')),
    source_id INTEGER,
    created_at INTEGER NOT NULL DEFAULT (unixepoch())
);

CREATE INDEX idx_team_ledger_game_time ON team_ledger(game_id, created_at DESC, id DESC);
CREATE INDEX idx_team_ledger_team ON team_ledger(game_id, team_id, currency);

CREATE TABLE timed_effects (
    id INTEGER PRIMARY KEY,
    game_id INTEGER NOT NULL REFERENCES game_sessions(id) ON DELETE CASCADE,
    kind TEXT NOT NULL
        CHECK (kind IN ('curse', 'powerup', 'channel_cooldown', 'immunity', 'other')),
    effect_type TEXT NOT NULL,
    label TEXT NOT NULL,
    channel_key TEXT,
    target_team_id INTEGER REFERENCES teams(id) ON DELETE CASCADE,
    source_team_id INTEGER REFERENCES teams(id) ON DELETE SET NULL,
    card_instance_id INTEGER,
    params_json TEXT NOT NULL DEFAULT '{}',
    -- Optional; these follow curse identity visibility.
    instructions TEXT,
    consequence TEXT,
    -- A card with no clock stays active until the GM ends it.
    duration_secs INTEGER NOT NULL CHECK (duration_secs > 0 OR
        (duration_secs = 0 AND card_instance_id IS NOT NULL AND started_at IS NULL AND remaining_secs = 0)),
    remaining_secs INTEGER NOT NULL CHECK (remaining_secs >= 0),
    started_at INTEGER,
    status TEXT NOT NULL DEFAULT 'active'
        CHECK (status IN ('active', 'expired', 'violated', 'cancelled')),
    created_at INTEGER NOT NULL DEFAULT (unixepoch()),
    ended_at INTEGER,
    FOREIGN KEY (game_id, card_instance_id) REFERENCES game_card_instances(game_id, id) ON DELETE CASCADE
);

CREATE INDEX idx_timed_effects_game_status ON timed_effects(game_id, status);
CREATE INDEX idx_timed_effects_target ON timed_effects(game_id, target_team_id, status);
CREATE INDEX idx_timed_effects_card ON timed_effects(game_id, card_instance_id) WHERE card_instance_id IS NOT NULL;

-- Per-game Card Pack selection & Setup-phase Curse Channel overrides
CREATE TABLE game_enabled_packs (
    game_id INTEGER NOT NULL REFERENCES game_sessions(id) ON DELETE CASCADE,
    pack_id TEXT NOT NULL,
    PRIMARY KEY (game_id, pack_id)
);

CREATE TABLE game_channel_overrides (
    game_id INTEGER NOT NULL REFERENCES game_sessions(id) ON DELETE CASCADE,
    channel_key TEXT NOT NULL,
    applies_to TEXT NOT NULL CHECK (applies_to IN ('hunted', 'all', 'none')),
    max_active INTEGER NOT NULL CHECK (max_active >= 0),
    cooldown_secs INTEGER NOT NULL CHECK (cooldown_secs >= 0),
    merge_into TEXT DEFAULT NULL CHECK (merge_into IS NULL OR merge_into != channel_key),
    PRIMARY KEY (game_id, channel_key)
);

-- Immutable start-of-game Card Pack snapshots (populated atomically on Setup -> Running)
CREATE TABLE game_curse_channels (
    id INTEGER PRIMARY KEY,
    game_id INTEGER NOT NULL REFERENCES game_sessions(id) ON DELETE CASCADE,
    channel_key TEXT NOT NULL,
    name TEXT NOT NULL,
    description TEXT NOT NULL,
    icon TEXT,
    color TEXT NOT NULL,
    applies_to TEXT NOT NULL CHECK (applies_to IN ('hunted', 'all', 'none')),
    max_active INTEGER NOT NULL CHECK (max_active >= 0),
    cooldown_secs INTEGER NOT NULL CHECK (cooldown_secs >= 0),
    -- End the channel's curses (and reset its cooldown) when The Box changes hands.
    clears_on_handoff BOOLEAN NOT NULL DEFAULT 0,
    UNIQUE (game_id, channel_key)
);

CREATE TABLE game_card_templates (
    id INTEGER PRIMARY KEY,
    game_id INTEGER NOT NULL REFERENCES game_sessions(id) ON DELETE CASCADE,
    pack_id TEXT NOT NULL,
    template_key TEXT NOT NULL,
    layout_json TEXT NOT NULL,
    fonts_json TEXT NOT NULL DEFAULT '{}',
    UNIQUE (game_id, pack_id, template_key)
);

CREATE TABLE game_cards (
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
    UNIQUE (game_id, pack_id, card_key),
    UNIQUE (game_id, id, kind),
    CHECK (kind <> 'curse' OR rarity IS NOT NULL)
);

CREATE INDEX idx_game_cards_game_kind ON game_cards(game_id, kind);

-- A physical copy survives a reshuffle. Its kind must match the game snapshot.
CREATE TABLE game_card_copies (
    id INTEGER PRIMARY KEY,
    game_id INTEGER NOT NULL,
    game_card_id INTEGER NOT NULL,
    kind TEXT NOT NULL,
    location TEXT NOT NULL CHECK (location IN ('deck', 'held', 'active', 'discard', 'spent')),
    FOREIGN KEY (game_id, game_card_id, kind) REFERENCES game_cards(game_id, id, kind) ON DELETE CASCADE,
    UNIQUE (game_id, id)
);
CREATE INDEX idx_card_stock ON game_card_copies(game_id, kind, location, game_card_id);

-- Each draw has its own identity and history, even for the same team and copy.
CREATE TABLE game_card_instances (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    game_id INTEGER NOT NULL,
    copy_id INTEGER NOT NULL,
    team_id INTEGER NOT NULL,
    vars_json TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(vars_json) AND json_type(vars_json) = 'object'),
    acquired_via TEXT NOT NULL CHECK (acquired_via IN ('deal', 'draw', 'reward', 'shop', 'backfire', 'gm')),
    acquired_at INTEGER NOT NULL DEFAULT (unixepoch()),
    closed_at INTEGER CHECK (closed_at IS NULL OR closed_at >= acquired_at),
    closed_reason TEXT CHECK (closed_reason IN ('completed', 'discarded', 'removed', 'expired')),
    CHECK ((closed_at IS NULL) = (closed_reason IS NULL)),
    FOREIGN KEY (game_id, copy_id) REFERENCES game_card_copies(game_id, id) ON DELETE CASCADE,
    FOREIGN KEY (game_id, team_id) REFERENCES teams(game_id, id) ON DELETE CASCADE,
    UNIQUE (game_id, id),
    UNIQUE (game_id, team_id, id)
);
CREATE UNIQUE INDEX idx_open_card_copy ON game_card_instances(copy_id) WHERE closed_at IS NULL;
CREATE INDEX idx_card_hand ON game_card_instances(game_id, team_id, id) WHERE closed_at IS NULL;

CREATE TABLE checkpoint_approvals (
    instance_id INTEGER NOT NULL REFERENCES game_card_instances(id) ON DELETE CASCADE,
    checkpoint_id TEXT NOT NULL,
    approved_at INTEGER NOT NULL DEFAULT (unixepoch()),
    -- The GM uses a shared login. Never store the admin session token here.
    approved_by TEXT NOT NULL,
    PRIMARY KEY (instance_id, checkpoint_id)
);

CREATE TABLE team_challenge_locks (
    id INTEGER PRIMARY KEY,
    game_id INTEGER NOT NULL,
    team_id INTEGER NOT NULL,
    -- NULL while the team is choosing a challenge.
    instance_id INTEGER,
    reason TEXT NOT NULL,
    created_at INTEGER NOT NULL DEFAULT (unixepoch()),
    cleared_at INTEGER CHECK (cleared_at IS NULL OR cleared_at >= created_at),
    FOREIGN KEY (game_id, team_id) REFERENCES teams(game_id, id) ON DELETE CASCADE,
    FOREIGN KEY (game_id, team_id, instance_id) REFERENCES game_card_instances(game_id, team_id, id) ON DELETE CASCADE
);
CREATE UNIQUE INDEX idx_open_team_challenge_lock ON team_challenge_locks(game_id, team_id) WHERE cleared_at IS NULL;

-- The scheduler, a GM ending an effect, pause-at-expiry and game completion
-- all settle through the same transition. A later draw can never be closed
-- by a stale timer from the previous draw of that copy.
CREATE TRIGGER settle_active_card
AFTER UPDATE OF status ON timed_effects
WHEN OLD.status = 'active' AND NEW.status <> 'active' AND NEW.card_instance_id IS NOT NULL
 AND NOT EXISTS (SELECT 1 FROM timed_effects WHERE card_instance_id = NEW.card_instance_id AND status = 'active')
 AND EXISTS (SELECT 1 FROM game_card_instances i JOIN game_card_copies c ON c.id = i.copy_id
             WHERE i.id = NEW.card_instance_id AND i.closed_at IS NULL AND c.location = 'active')
BEGIN
    UPDATE game_card_copies SET location = CASE WHEN kind = 'powerup' THEN 'spent' ELSE 'discard' END
    WHERE id = (SELECT copy_id FROM game_card_instances WHERE id = NEW.card_instance_id);
    UPDATE game_card_instances SET closed_at = max(acquired_at, coalesce(NEW.ended_at, unixepoch())),
        closed_reason = CASE WHEN NEW.status = 'expired' THEN 'expired' ELSE 'removed' END
    WHERE id = NEW.card_instance_id;
    UPDATE game_sessions SET card_revision = card_revision + 1 WHERE id = NEW.game_id;
END;

CREATE TABLE game_pack_assets (
    game_id INTEGER NOT NULL REFERENCES game_sessions(id) ON DELETE CASCADE,
    pack_id TEXT NOT NULL,
    rel_path TEXT NOT NULL,
    content_type TEXT NOT NULL,
    sha256 TEXT NOT NULL,
    data BLOB NOT NULL,
    PRIMARY KEY (game_id, pack_id, rel_path)
);
