-- no-transaction
-- M6: playing curses and power-ups, part 1 of 2. Part 2 is
-- 20261221090001_card_play_columns.sql.
--
-- Runs outside sqlx's transaction so foreign keys can be switched off while
-- game_card_instances is rebuilt with 'incoming' (a card another team played
-- on this one). SQLite can't change a CHECK in place, and with foreign keys
-- on, dropping the old table would cascade into every table that refers to it.
--
-- sqlx records a no-transaction migration only after the script has run, so
-- an upgrade cut off between the two runs this again. That's why this file
-- does nothing but the rebuild, which comes out the same however often it
-- runs: everything else is in part 2, inside sqlx's own transaction.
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
-- Carry the id sequence across, so a card drawn later never reuses the id of
-- one deleted with its game. Copying the rows only raises the new table's
-- sequence to the highest id left.
DELETE FROM sqlite_sequence WHERE name = 'game_card_instances_new';
INSERT INTO sqlite_sequence (name, seq)
SELECT 'game_card_instances_new',
       max(coalesce((SELECT max(seq) FROM sqlite_sequence WHERE name = 'game_card_instances'), 0),
           coalesce((SELECT max(id) FROM game_card_instances_new), 0));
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

COMMIT;
PRAGMA foreign_keys = ON;
