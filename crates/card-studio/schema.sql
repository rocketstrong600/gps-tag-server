-- The tables a game with cards reads and writes, after Flow's and Proof's. A
-- game copies this into its first migration and adds its own beside it.

-- Goes up when a team's hand changes, and when what the shop could give does,
-- so a page can tell an old answer from a new one.
ALTER TABLE game_sessions ADD COLUMN card_revision INTEGER NOT NULL DEFAULT 0 CHECK (card_revision >= 0);
ALTER TABLE game_sessions ADD COLUMN shop_revision INTEGER NOT NULL DEFAULT 0;

-- The packs a game will play with, and what the Gamemaster changed in them.
CREATE TABLE game_enabled_packs (
    game_id INTEGER NOT NULL REFERENCES game_sessions(id) ON DELETE CASCADE,
    pack_id TEXT NOT NULL,
    PRIMARY KEY (game_id, pack_id)
);
-- Standing cards the game leaves out.
CREATE TABLE game_excluded_cards (
    game_id INTEGER NOT NULL REFERENCES game_sessions(id) ON DELETE CASCADE,
    pack_id TEXT NOT NULL,
    card_key TEXT NOT NULL,
    PRIMARY KEY (game_id, pack_id, card_key)
);
CREATE TABLE game_channel_overrides (
    game_id INTEGER NOT NULL REFERENCES game_sessions(id) ON DELETE CASCADE,
    channel_key TEXT NOT NULL,
    -- Whom it protects: a role's id in card-game.toml, 'all' or 'none'.
    applies_to TEXT NOT NULL,
    max_active INTEGER NOT NULL CHECK (max_active >= 0),
    cooldown_secs INTEGER NOT NULL CHECK (cooldown_secs >= 0),
    merge_into TEXT DEFAULT NULL CHECK (merge_into IS NULL OR merge_into != channel_key),
    PRIMARY KEY (game_id, channel_key)
);

-- A game's numbers for one of its card types.
CREATE TABLE game_card_types (
    game_id INTEGER NOT NULL REFERENCES game_sessions(id) ON DELETE CASCADE,
    -- The type's id in card-game.toml.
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

-- The game's own copy of its packs, made as it starts, so editing a pack
-- doesn't change a game that's under way.
CREATE TABLE game_cards (
    id INTEGER PRIMARY KEY,
    game_id INTEGER NOT NULL REFERENCES game_sessions(id) ON DELETE CASCADE,
    pack_id TEXT NOT NULL,
    card_key TEXT NOT NULL,
    kind TEXT NOT NULL,
    category TEXT NOT NULL,
    channel_key TEXT,
    -- Only cards bought unseen have a rarity.
    rarity INTEGER CHECK (rarity IS NULL OR rarity BETWEEN 1 AND 100),
    can_backfire BOOLEAN NOT NULL DEFAULT 1,
    copies INTEGER NOT NULL DEFAULT 1 CHECK (copies >= 1),
    template_key TEXT NOT NULL,
    definition_json TEXT NOT NULL,
    -- Every team holds the card all game, and it has no copies in the deck.
    standing BOOLEAN NOT NULL DEFAULT 0 CHECK (standing IN (0, 1)),
    -- Its type never runs out: a copy is made as a team gets one.
    unlimited BOOLEAN NOT NULL DEFAULT 0 CHECK (unlimited IN (0, 1)),
    UNIQUE (game_id, pack_id, card_key),
    UNIQUE (game_id, id, kind)
);
CREATE INDEX idx_game_cards_game_kind ON game_cards(game_id, kind);

CREATE TABLE game_card_templates (
    id INTEGER PRIMARY KEY,
    game_id INTEGER NOT NULL REFERENCES game_sessions(id) ON DELETE CASCADE,
    pack_id TEXT NOT NULL,
    template_key TEXT NOT NULL,
    layout_json TEXT NOT NULL,
    fonts_json TEXT NOT NULL DEFAULT '{}',
    UNIQUE (game_id, pack_id, template_key)
);
CREATE TABLE game_pack_assets (
    game_id INTEGER NOT NULL REFERENCES game_sessions(id) ON DELETE CASCADE,
    pack_id TEXT NOT NULL,
    rel_path TEXT NOT NULL,
    content_type TEXT NOT NULL,
    sha256 TEXT NOT NULL,
    data BLOB NOT NULL,
    PRIMARY KEY (game_id, pack_id, rel_path)
);
-- How many cards can work on a team at once, by channel. The name is GPS
-- Tag's, from before other games could use it.
CREATE TABLE game_curse_channels (
    id INTEGER PRIMARY KEY,
    game_id INTEGER NOT NULL REFERENCES game_sessions(id) ON DELETE CASCADE,
    channel_key TEXT NOT NULL,
    name TEXT NOT NULL,
    description TEXT NOT NULL,
    icon TEXT,
    color TEXT NOT NULL,
    applies_to TEXT NOT NULL,
    max_active INTEGER NOT NULL CHECK (max_active >= 0),
    cooldown_secs INTEGER NOT NULL CHECK (cooldown_secs >= 0),
    -- End what's on it, and its cooldown, when what one team holds changes hands.
    clears_on_handoff BOOLEAN NOT NULL DEFAULT 0,
    UNIQUE (game_id, channel_key)
);

-- Each copy of a card, and which pile it's in.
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
CREATE TRIGGER mystery_stock_changed
AFTER UPDATE OF location ON game_card_copies
WHEN OLD.location <> NEW.location
 AND NOT EXISTS (SELECT 1 FROM game_card_types t
                 WHERE t.game_id = NEW.game_id AND t.kind = NEW.kind AND t.odds_json IS NULL)
BEGIN
    UPDATE game_sessions SET shop_revision = shop_revision + 1 WHERE id = NEW.game_id;
END;

-- A copy while one team has it, from being dealt to leaving its hand.
CREATE TABLE game_card_instances (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    game_id INTEGER NOT NULL,
    copy_id INTEGER NOT NULL,
    team_id INTEGER NOT NULL,
    vars_json TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(vars_json) AND json_type(vars_json) = 'object'),
    acquired_via TEXT NOT NULL CHECK (acquired_via IN ('deal', 'draw', 'reward', 'shop', 'backfire', 'gm', 'incoming')),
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
-- Proof for a card the team no longer has isn't wanted.
CREATE TRIGGER close_card_submissions
AFTER UPDATE OF closed_at ON game_card_instances
WHEN OLD.closed_at IS NULL AND NEW.closed_at IS NOT NULL
BEGIN
    UPDATE submissions SET status = 'cancelled', next_attempt_at = NULL
    WHERE asked_by = 'card' AND subject_id = NEW.id AND status IN ('pending', 'needs_review', 'appealed');
    DELETE FROM capture_tokens WHERE asked_by = 'card' AND subject_id = NEW.id AND used_at IS NULL;
END;

CREATE TABLE checkpoint_approvals (
    instance_id INTEGER NOT NULL REFERENCES game_card_instances(id) ON DELETE CASCADE,
    checkpoint_id TEXT NOT NULL,
    approved_at INTEGER NOT NULL DEFAULT (unixepoch()),
    -- The GM uses a shared login. Never store the admin session token here.
    approved_by TEXT NOT NULL,
    submission_id INTEGER REFERENCES submissions(id) ON DELETE SET NULL,
    PRIMARY KEY (instance_id, checkpoint_id)
);

-- A card a team has to do before it can claim. The name is GPS Tag's too.
CREATE TABLE team_challenge_locks (
    id INTEGER PRIMARY KEY,
    game_id INTEGER NOT NULL,
    team_id INTEGER NOT NULL,
    -- NULL while the team is choosing a card.
    instance_id INTEGER,
    reason TEXT NOT NULL,
    created_at INTEGER NOT NULL DEFAULT (unixepoch()),
    cleared_at INTEGER CHECK (cleared_at IS NULL OR cleared_at >= created_at),
    FOREIGN KEY (game_id, team_id) REFERENCES teams(game_id, id) ON DELETE CASCADE,
    FOREIGN KEY (game_id, team_id, instance_id) REFERENCES game_card_instances(game_id, team_id, id) ON DELETE CASCADE
);
CREATE UNIQUE INDEX idx_open_team_challenge_lock ON team_challenge_locks(game_id, team_id) WHERE cleared_at IS NULL;

-- What cards have told a team.
CREATE TABLE team_intel_reports (
    id INTEGER PRIMARY KEY,
    game_id INTEGER NOT NULL REFERENCES game_sessions(id) ON DELETE CASCADE,
    team_id INTEGER NOT NULL REFERENCES teams(id) ON DELETE CASCADE,
    card_instance_id INTEGER,
    -- Shared evidence: the approved submission the team may view.
    submission_id INTEGER REFERENCES submissions(id) ON DELETE SET NULL,
    kind TEXT NOT NULL,
    title TEXT NOT NULL,
    summary TEXT NOT NULL,
    payload_json TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(payload_json)),
    created_at INTEGER NOT NULL DEFAULT (unixepoch()),
    -- The card in the team's hand it's kept with.
    hand_instance_id INTEGER REFERENCES game_card_instances(id) ON DELETE SET NULL,
    FOREIGN KEY (game_id, card_instance_id) REFERENCES game_card_instances(game_id, id) ON DELETE CASCADE
);
CREATE INDEX idx_team_intel ON team_intel_reports(game_id, team_id, created_at DESC);
CREATE INDEX idx_intel_in_hand ON team_intel_reports(game_id, team_id, hand_instance_id)
    WHERE hand_instance_id IS NOT NULL;

-- What the Gamemaster is asked to look at, such as a reward with no card left.
CREATE TABLE game_card_notices (
    id INTEGER PRIMARY KEY,
    game_id INTEGER NOT NULL REFERENCES game_sessions(id) ON DELETE CASCADE,
    team_id INTEGER NOT NULL REFERENCES teams(id) ON DELETE CASCADE,
    reason TEXT NOT NULL,
    message TEXT NOT NULL,
    acknowledged_at INTEGER
);
CREATE INDEX pending_card_notices ON game_card_notices(game_id) WHERE acknowledged_at IS NULL;

-- A card's effects are Flow's timers. `kind` is 'curse' for one played against
-- its team, 'powerup' for the team's own and 'channel_cooldown'.
ALTER TABLE timed_effects ADD COLUMN channel_key TEXT;
-- The card as the team it's on has it, and as whoever played it had it, if
-- that's another copy.
ALTER TABLE timed_effects ADD COLUMN card_instance_id INTEGER REFERENCES game_card_instances(id) ON DELETE CASCADE;
ALTER TABLE timed_effects ADD COLUMN source_instance_id INTEGER REFERENCES game_card_instances(id) ON DELETE CASCADE;
ALTER TABLE timed_effects ADD COLUMN params_json TEXT NOT NULL DEFAULT '{}';
CREATE INDEX idx_timed_effects_target ON timed_effects(game_id, target_team_id, status);
CREATE INDEX idx_timed_effects_card ON timed_effects(game_id, card_instance_id) WHERE card_instance_id IS NOT NULL;
-- A card leaves play with its last effect.
CREATE TRIGGER settle_active_card
AFTER UPDATE OF status ON timed_effects
WHEN OLD.status = 'active' AND NEW.status <> 'active' AND NEW.card_instance_id IS NOT NULL
 AND NOT EXISTS (SELECT 1 FROM timed_effects WHERE card_instance_id = NEW.card_instance_id AND status = 'active')
 AND EXISTS (SELECT 1 FROM game_card_instances i JOIN game_card_copies c ON c.id = i.copy_id
             WHERE i.id = NEW.card_instance_id AND i.closed_at IS NULL AND c.location = 'active')
BEGIN
    UPDATE game_card_copies SET location = CASE
        WHEN EXISTS (
            SELECT 1 FROM game_cards g
            WHERE g.id = game_card_copies.game_card_id AND (g.unlimited OR g.standing)
        ) THEN 'spent' ELSE 'discard' END
    WHERE id = (SELECT copy_id FROM game_card_instances WHERE id = NEW.card_instance_id)
     AND NOT EXISTS (SELECT 1 FROM timed_effects e JOIN game_card_instances i ON i.id = e.source_instance_id
                     WHERE e.status = 'active' AND i.copy_id = game_card_copies.id);
    UPDATE game_card_instances SET closed_at = max(acquired_at, coalesce(NEW.ended_at, unixepoch())),
        closed_reason = CASE WHEN NEW.status = 'expired' THEN 'expired' ELSE 'removed' END
    WHERE id = NEW.card_instance_id;
    UPDATE game_sessions SET card_revision = card_revision + 1 WHERE id = NEW.game_id;
END;
CREATE TRIGGER settle_source_card
AFTER UPDATE OF status ON timed_effects
WHEN OLD.status = 'active' AND NEW.status <> 'active' AND NEW.source_instance_id IS NOT NULL
 AND EXISTS (SELECT 1 FROM game_card_instances i JOIN game_card_copies c ON c.id = i.copy_id
             WHERE i.id = NEW.source_instance_id AND c.location = 'active')
 AND NOT EXISTS (SELECT 1 FROM game_card_instances i
             JOIN timed_effects e ON i.id IN (e.card_instance_id, e.source_instance_id)
             WHERE e.status = 'active'
             AND i.copy_id = (SELECT copy_id FROM game_card_instances WHERE id = NEW.source_instance_id))
BEGIN
    UPDATE game_card_copies SET location = CASE
        WHEN EXISTS (
            SELECT 1 FROM game_cards g
            WHERE g.id = game_card_copies.game_card_id AND (g.unlimited OR g.standing)
        ) THEN 'spent' ELSE 'discard' END
    WHERE id = (SELECT copy_id FROM game_card_instances WHERE id = NEW.source_instance_id);
    UPDATE game_sessions SET card_revision = card_revision + 1 WHERE id = NEW.game_id;
END;
