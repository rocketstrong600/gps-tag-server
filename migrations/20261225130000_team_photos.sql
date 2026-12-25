-- One bounded JPEG and a small player thumbnail per team. Replacing it and deleting a team or game also
-- removes the old photo. These are never submissions or Decision Model inputs.
ALTER TABLE teams ADD COLUMN photo_version INTEGER NOT NULL DEFAULT 0;
ALTER TABLE teams ADD COLUMN photo_jpeg BLOB;
ALTER TABLE teams ADD COLUMN photo_bubble BLOB;

-- A different line-up needs a fresh photo, even if a phone was still
-- uploading when it changed. Once play starts keep the original reference.
CREATE TRIGGER team_photo_move AFTER UPDATE OF team_id, number_confirmed ON players
WHEN (OLD.team_id IS NOT NEW.team_id OR OLD.number_confirmed <> NEW.number_confirmed)
 AND EXISTS (SELECT 1 FROM game_sessions WHERE id = NEW.game_id AND status = 'setup')
BEGIN
    UPDATE teams SET photo_version = photo_version + 1, photo_jpeg = NULL, photo_bubble = NULL
    WHERE (id = OLD.team_id AND OLD.number_confirmed) OR (id = NEW.team_id AND NEW.number_confirmed);
END;

CREATE TRIGGER team_photo_leave AFTER DELETE ON players
WHEN OLD.number_confirmed AND EXISTS (SELECT 1 FROM game_sessions WHERE id = OLD.game_id AND status = 'setup')
BEGIN
    UPDATE teams SET photo_version = photo_version + 1, photo_jpeg = NULL, photo_bubble = NULL WHERE id = OLD.team_id;
END;

CREATE TRIGGER team_photo_join AFTER INSERT ON players
WHEN NEW.number_confirmed AND EXISTS (SELECT 1 FROM game_sessions WHERE id = NEW.game_id AND status = 'setup')
BEGIN
    UPDATE teams SET photo_version = photo_version + 1, photo_jpeg = NULL, photo_bubble = NULL WHERE id = NEW.team_id;
END;
