-- A curse that puts a challenge on another team's clock (assign_challenge)
-- has no card of its own on their table. Its copy went back to the discard
-- pile the moment it was played, so the same card could be bought and played
-- again while its last play was still running. Now the copy stays in play
-- until the clocks it started have ended, like any other curse's.

-- Take back the copies of the ones running now, unless they're out again.
UPDATE game_card_copies SET location = 'active'
WHERE location IN ('deck', 'discard') AND id IN (
    SELECT i.copy_id FROM timed_effects e JOIN game_card_instances i ON i.id = e.source_instance_id
    WHERE e.status = 'active');

-- One copy can have clocks of both kinds, on its own card and on a challenge
-- it passed on. Its card goes when its own have ended, and the copy goes back
-- once none of either run.
DROP TRIGGER settle_active_card;
CREATE TRIGGER settle_active_card
AFTER UPDATE OF status ON timed_effects
WHEN OLD.status = 'active' AND NEW.status <> 'active' AND NEW.card_instance_id IS NOT NULL
 AND NOT EXISTS (SELECT 1 FROM timed_effects WHERE card_instance_id = NEW.card_instance_id AND status = 'active')
 AND EXISTS (SELECT 1 FROM game_card_instances i JOIN game_card_copies c ON c.id = i.copy_id
             WHERE i.id = NEW.card_instance_id AND i.closed_at IS NULL AND c.location = 'active')
BEGIN
    UPDATE game_card_copies SET location = CASE
        WHEN kind = 'powerup' OR EXISTS (
            SELECT 1 FROM game_cards g
            WHERE g.id = game_card_copies.game_card_id AND g.standing = 1
        ) THEN 'spent' ELSE 'discard' END
    WHERE id = (SELECT copy_id FROM game_card_instances WHERE id = NEW.card_instance_id)
     AND NOT EXISTS (SELECT 1 FROM timed_effects e JOIN game_card_instances i ON i.id = e.source_instance_id
                     WHERE e.status = 'active' AND i.copy_id = game_card_copies.id);
    UPDATE game_card_instances SET closed_at = max(acquired_at, coalesce(NEW.ended_at, unixepoch())),
        closed_reason = CASE WHEN NEW.status = 'expired' THEN 'expired' ELSE 'removed' END
    WHERE id = NEW.card_instance_id;
    UPDATE game_sessions SET card_revision = card_revision + 1 WHERE id = NEW.game_id;
END;

CREATE TRIGGER settle_source_card
AFTER UPDATE OF status ON timed_effects
WHEN OLD.status = 'active' AND NEW.status <> 'active' AND NEW.source_instance_id IS NOT NULL
 AND EXISTS (SELECT 1 FROM game_card_instances i JOIN game_card_copies c ON c.id = i.copy_id
             WHERE i.id = NEW.source_instance_id AND c.location = 'active')
 AND NOT EXISTS (SELECT 1 FROM game_card_instances i
             JOIN timed_effects e ON i.id IN (e.card_instance_id, e.source_instance_id)
             WHERE e.status = 'active'
             AND i.copy_id = (SELECT copy_id FROM game_card_instances WHERE id = NEW.source_instance_id))
BEGIN
    UPDATE game_card_copies SET location = CASE WHEN kind = 'powerup' THEN 'spent' ELSE 'discard' END
    WHERE id = (SELECT copy_id FROM game_card_instances WHERE id = NEW.source_instance_id);
    UPDATE game_sessions SET card_revision = card_revision + 1 WHERE id = NEW.game_id;
END;
