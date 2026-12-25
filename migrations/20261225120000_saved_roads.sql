-- The streets around The Box, for a curse against crossing one.
CREATE TABLE saved_roads (
    id INTEGER PRIMARY KEY,
    lat REAL NOT NULL,
    lon REAL NOT NULL,
    radius_m REAL NOT NULL,
    -- Each road as its points, [[lat, lon], ...].
    roads_json TEXT NOT NULL,
    saved_at INTEGER NOT NULL
);
