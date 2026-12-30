-- The tables Map reads and writes, after Flow's. A game copies these into its
-- first migration and adds its own beside it.

-- The parts of a game's map, drawn and named by the Gamemaster. They may
-- overlap: where they do, the one on top counts.
CREATE TABLE game_sectors (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    game_id INTEGER NOT NULL REFERENCES game_sessions(id) ON DELETE CASCADE,
    name TEXT NOT NULL CHECK (length(name) BETWEEN 1 AND 40 AND name = trim(name)),
    -- The outline, a JSON array of [lon, lat] corners. The last corner joins
    -- back to the first rather than repeating it.
    outline_json TEXT NOT NULL CHECK (json_valid(outline_json) AND json_type(outline_json) = 'array'
                                      AND json_array_length(outline_json) >= 3),
    -- Goes up with each change, so an edit made from an older copy (another
    -- Gamemaster's tab) is refused rather than undoing this one.
    revision INTEGER NOT NULL DEFAULT 1,
    -- Stacking order: higher is on top. A new sector goes on top; ties go to
    -- the newer one.
    layer INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL DEFAULT (unixepoch()),
    updated_at INTEGER NOT NULL DEFAULT (unixepoch())
);
CREATE UNIQUE INDEX idx_sector_name ON game_sectors(game_id, name COLLATE NOCASE);

-- Places around the game, saved ahead so the nearest of a kind comes from here
-- rather than an outside map service that may be busy when it's asked for.
CREATE TABLE saved_places (
    id INTEGER PRIMARY KEY,
    -- What was looked for, as the game names it ("restaurant").
    place_type TEXT NOT NULL,
    -- Every one within radius_m of here is in places_json.
    lat REAL NOT NULL,
    lon REAL NOT NULL,
    radius_m REAL NOT NULL,
    -- [{"name", "lat", "lon"}]
    places_json TEXT NOT NULL CHECK (json_valid(places_json)),
    saved_at INTEGER NOT NULL
);
CREATE INDEX idx_saved_places_type ON saved_places(place_type);
