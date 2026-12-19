-- Changes to another team's private hand do not invalidate a shop preview.
ALTER TABLE game_sessions ADD COLUMN shop_revision INTEGER NOT NULL DEFAULT 0;

CREATE TRIGGER curse_stock_changed
AFTER UPDATE OF location ON game_card_copies
WHEN NEW.kind = 'curse' AND OLD.location <> NEW.location
BEGIN
    UPDATE game_sessions SET shop_revision = shop_revision + 1 WHERE id = NEW.game_id;
END;

CREATE TRIGGER curse_roles_changed
AFTER UPDATE OF hunted_team_id ON game_sessions
WHEN OLD.hunted_team_id IS NOT NEW.hunted_team_id
BEGIN
    UPDATE game_sessions SET shop_revision = shop_revision + 1 WHERE id = NEW.id;
END;

CREATE TABLE game_card_notices (
    id INTEGER PRIMARY KEY,
    game_id INTEGER NOT NULL REFERENCES game_sessions(id) ON DELETE CASCADE,
    team_id INTEGER NOT NULL REFERENCES teams(id) ON DELETE CASCADE,
    reason TEXT NOT NULL,
    message TEXT NOT NULL,
    acknowledged_at INTEGER
);
CREATE INDEX pending_card_notices ON game_card_notices(game_id) WHERE acknowledged_at IS NULL;
