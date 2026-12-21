-- M6: the sectors Echo names, drawn and named by the Gamemaster on the game's
-- map. Sectors may overlap; a place inside two is in both.
CREATE TABLE game_sectors (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    game_id INTEGER NOT NULL REFERENCES game_sessions(id) ON DELETE CASCADE,
    name TEXT NOT NULL CHECK (length(name) BETWEEN 1 AND 40 AND name = trim(name)),
    -- The outline, a JSON array of [lon, lat] corners. The last corner joins
    -- back to the first rather than repeating it.
    outline_json TEXT NOT NULL CHECK (json_valid(outline_json) AND json_type(outline_json) = 'array'
                                      AND json_array_length(outline_json) >= 3),
    created_at INTEGER NOT NULL DEFAULT (unixepoch()),
    updated_at INTEGER NOT NULL DEFAULT (unixepoch())
);
CREATE UNIQUE INDEX idx_sector_name ON game_sectors(game_id, name COLLATE NOCASE);
