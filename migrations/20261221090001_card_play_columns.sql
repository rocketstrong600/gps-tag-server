-- M6: playing curses and power-ups, part 2 of 2. Part 1,
-- 20261221090000_card_play.sql, rebuilt game_card_instances.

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
