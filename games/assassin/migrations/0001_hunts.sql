-- When the game was last paused. Proof asks as it resumes.
ALTER TABLE game_sessions ADD COLUMN paused_at INTEGER;

-- Who each team is after, and who it has caught.
CREATE TABLE hunts (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    team_id INTEGER NOT NULL REFERENCES teams(id) ON DELETE CASCADE,
    target_id INTEGER NOT NULL REFERENCES teams(id) ON DELETE CASCADE,
    caught_at INTEGER,
    CHECK (target_id <> team_id)
);
CREATE UNIQUE INDEX idx_open_hunt ON hunts(team_id) WHERE caught_at IS NULL;
CREATE INDEX idx_hunted ON hunts(target_id) WHERE caught_at IS NULL;
