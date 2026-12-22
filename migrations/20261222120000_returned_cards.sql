-- A card that asked another team for proof comes back to the hand it was
-- played from with that proof on it (Scrying's photo). While it's there, this
-- is the played card's own instance; it's cleared when the team puts the card
-- away, and the report stays in the team's log.
ALTER TABLE team_intel_reports ADD COLUMN hand_instance_id INTEGER
    REFERENCES game_card_instances(id) ON DELETE SET NULL;
CREATE INDEX idx_intel_in_hand ON team_intel_reports(game_id, team_id, hand_instance_id)
    WHERE hand_instance_id IS NOT NULL;
