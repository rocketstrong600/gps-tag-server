-- A deadline waits for a recording that's still arriving and for a rejection
-- that can still be appealed. One time on the effect stood for both, and
-- nothing cleared it when the recording had landed or the appeal was decided:
-- a card could sit at 00:00 for ten minutes, refusing new proof. Each wait now
-- lives on what it waits for, and ends with it.

-- How many uploads are under way with this token, and when the last one began.
-- A phone that lost touch may send again before the first try has failed.
ALTER TABLE capture_tokens ADD COLUMN sending INTEGER NOT NULL DEFAULT 0 CHECK (sending >= 0);
ALTER TABLE capture_tokens ADD COLUMN sending_at INTEGER;

-- How long the team has to appeal a rejected attempt. Unset once the attempt
-- is appealed or the step is tried again.
ALTER TABLE submissions ADD COLUMN appeal_until INTEGER;

-- A game under way keeps the two minutes it was promised for the last attempt
-- at each step.
UPDATE submissions SET appeal_until = decided_at + 120
WHERE status = 'rejected' AND decided_by IN ('ai', 'gps')
 AND NOT EXISTS (SELECT 1 FROM submissions l WHERE l.instance_id = submissions.instance_id
                 AND l.checkpoint_id = submissions.checkpoint_id AND l.id > submissions.id)
 AND NOT EXISTS (SELECT 1 FROM checkpoint_approvals a WHERE a.instance_id = submissions.instance_id
                 AND a.checkpoint_id = submissions.checkpoint_id)
 AND instance_id IN (SELECT card_instance_id FROM timed_effects WHERE status = 'active' AND hold_until IS NOT NULL);

ALTER TABLE timed_effects DROP COLUMN hold_until;
