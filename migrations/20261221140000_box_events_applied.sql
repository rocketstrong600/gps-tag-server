-- When the server acted on a Box event. The Box's record is stored and
-- acknowledged first, then applied: a violation's penalty runs once, in the
-- same commit that sets this, so a restart in between can't lose it and a
-- resent event can't charge it twice.
ALTER TABLE box_events ADD COLUMN applied_at INTEGER;

-- Everything already stored was handled when it arrived.
UPDATE box_events SET applied_at = received_at;

CREATE INDEX idx_box_events_unapplied ON box_events(id) WHERE applied_at IS NULL;
