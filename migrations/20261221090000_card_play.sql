-- no-transaction
-- M6: playing curses and power-ups.
--
-- Runs outside sqlx's transaction so foreign keys can be switched off while
-- game_card_instances is rebuilt with 'incoming' (a card another team played
-- on this one). SQLite can't change a CHECK in place, and with foreign keys
-- on, dropping the old table would cascade into every table that refers to it.
PRAGMA foreign_keys = OFF;
BEGIN;

-- Both triggers name game_card_instances: one is dropped with the table, and
-- the other would stop the rename from validating while the table is missing.
DROP TRIGGER settle_active_card;

CREATE TABLE game_card_instances_new (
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
INSERT INTO game_card_instances_new
    (id, game_id, copy_id, team_id, vars_json, acquired_via, acquired_at, closed_at, closed_reason)
SELECT id, game_id, copy_id, team_id, vars_json, acquired_via, acquired_at, closed_at, closed_reason
FROM game_card_instances;
DROP TABLE game_card_instances;
ALTER TABLE game_card_instances_new RENAME TO game_card_instances;

CREATE UNIQUE INDEX idx_open_card_copy ON game_card_instances(copy_id) WHERE closed_at IS NULL;
CREATE INDEX idx_card_hand ON game_card_instances(game_id, team_id, id) WHERE closed_at IS NULL;

CREATE TRIGGER close_card_submissions
AFTER UPDATE OF closed_at ON game_card_instances
WHEN OLD.closed_at IS NULL AND NEW.closed_at IS NOT NULL
BEGIN
    UPDATE submissions SET status = 'cancelled', next_attempt_at = NULL
    WHERE instance_id = NEW.id AND status IN ('pending', 'needs_review', 'appealed');
    DELETE FROM capture_tokens WHERE instance_id = NEW.id AND used_at IS NULL;
END;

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

-- A deadline that waits for its team to be told (an SMS sent, a call answered
-- or the prompt on screen) is stopped like a paused one until then, and a
-- resume doesn't start it.
ALTER TABLE timed_effects ADD COLUMN awaiting_notice BOOLEAN NOT NULL DEFAULT 0
    CHECK (awaiting_notice = 0 OR started_at IS NULL);

-- A deadline whose proof began sending in time, or was turned down in time
-- to appeal, doesn't run out before this.
ALTER TABLE timed_effects ADD COLUMN hold_until INTEGER;

-- The card whose on_expire / on_violation the effect runs, when it isn't the
-- card the effect sits on: *Not It* puts its deadline on the passed challenge.
ALTER TABLE timed_effects ADD COLUMN source_instance_id INTEGER REFERENCES game_card_instances(id) ON DELETE CASCADE;

-- The deadline a message tells its team about: its delivery starts the clock.
ALTER TABLE comms_queue ADD COLUMN effect_id INTEGER REFERENCES timed_effects(id) ON DELETE SET NULL;
CREATE INDEX idx_comms_queue_effect ON comms_queue(effect_id) WHERE effect_id IS NOT NULL;

-- What a power-up told a team, or proof another team was made to send it.
-- Private to the team, and kept for the game's history.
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
    FOREIGN KEY (game_id, card_instance_id) REFERENCES game_card_instances(game_id, id) ON DELETE CASCADE
);
CREATE INDEX idx_team_intel ON team_intel_reports(game_id, team_id, created_at DESC);

COMMIT;
PRAGMA foreign_keys = ON;
