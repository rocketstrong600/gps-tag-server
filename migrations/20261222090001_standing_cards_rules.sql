-- Standing cards, part 2 of 2. Part 1, 20261222090000_standing_cards.sql,
-- rebuilt game_cards with a standing column.

-- A standing card stays in its team's hand. Each play lands a copy of its
-- own, which is spent when its effects end rather than going to the discard
-- pile, where a reshuffle would put it in the deck.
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
            WHERE g.id = game_card_copies.game_card_id AND g.standing IS NOT NULL
        ) THEN 'spent' ELSE 'discard' END
    WHERE id = (SELECT copy_id FROM game_card_instances WHERE id = NEW.card_instance_id);
    UPDATE game_card_instances SET closed_at = max(acquired_at, coalesce(NEW.ended_at, unixepoch())),
        closed_reason = CASE WHEN NEW.status = 'expired' THEN 'expired' ELSE 'removed' END
    WHERE id = NEW.card_instance_id;
    UPDATE game_sessions SET card_revision = card_revision + 1 WHERE id = NEW.game_id;
END;

-- Cards a game leaves out of its enabled packs, chosen in Setup. A standing
-- card is in the game with its pack unless the Gamemaster switches it off.
CREATE TABLE game_excluded_cards (
    game_id INTEGER NOT NULL REFERENCES game_sessions(id) ON DELETE CASCADE,
    pack_id TEXT NOT NULL,
    card_key TEXT NOT NULL,
    PRIMARY KEY (game_id, pack_id, card_key)
);

-- Photo tag is a standing card now, and its freeze is the card's own Don't
-- Move, so the game setting goes.
ALTER TABLE game_sessions DROP COLUMN photo_tag_freeze_secs;
