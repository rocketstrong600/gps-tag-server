-- The Boxes allowed to connect, by their Ed25519 public key (`box_proto::auth`).
-- The server keeps no Box secret: removing a row revokes that Box.
CREATE TABLE box_keys (
    box_id TEXT PRIMARY KEY,
    public_key TEXT NOT NULL UNIQUE,
    registered_at INTEGER NOT NULL DEFAULT (unixepoch())
);
