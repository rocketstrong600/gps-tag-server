-- A reactivated game must not inherit telemetry from the intervening game.
ALTER TABLE game_sessions ADD COLUMN spectator_live_since INTEGER;

UPDATE game_sessions SET spectator_live_since = unixepoch()
WHERE is_active = 1 AND status IN ('running', 'paused');

CREATE TRIGGER open_spectator_window
AFTER UPDATE OF is_active, status ON game_sessions
WHEN NEW.is_active = 1 AND NEW.status IN ('running', 'paused')
 AND (OLD.is_active = 0 OR OLD.status = 'setup')
BEGIN
    UPDATE game_sessions SET spectator_live_since = unixepoch() WHERE id = NEW.id;
END;

-- Older queue entries duplicated the confirmation code in the message body.
UPDATE comms_queue SET body = 'Phone verification' WHERE purpose = 'verify';
UPDATE players SET confirmation_code = '' WHERE number_confirmed = 1;
