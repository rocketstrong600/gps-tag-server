-- Places around The Box, saved ahead so Take-Out answers from here rather than
-- waiting on an outside map service that may be down when it's played.
CREATE TABLE saved_places (
    id INTEGER PRIMARY KEY,
    -- What was looked for, as the card names it ("restaurant").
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
