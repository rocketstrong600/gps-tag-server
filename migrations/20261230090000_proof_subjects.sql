-- Proof can be for anything a part of the game asks for by number, not only a
-- card in a hand. `asked_by` names the part, which knows what its numbers and
-- steps mean. So far only the cards ask: a number is the card's instance and a
-- step its checkpoint.

-- Renaming would rewrite these to match, but they're clearer written out.
DROP TRIGGER close_card_submissions;
DROP INDEX idx_open_submission;
DROP INDEX idx_approved_submission;
DROP INDEX idx_capture_tokens_instance;

ALTER TABLE submissions RENAME COLUMN instance_id TO subject_id;
ALTER TABLE submissions RENAME COLUMN checkpoint_id TO step_id;
ALTER TABLE submissions ADD COLUMN asked_by TEXT NOT NULL DEFAULT 'card';

ALTER TABLE capture_tokens RENAME COLUMN instance_id TO subject_id;
ALTER TABLE capture_tokens RENAME COLUMN checkpoint_id TO step_id;
ALTER TABLE capture_tokens ADD COLUMN asked_by TEXT NOT NULL DEFAULT 'card';

-- A step has at most one attempt in flight, and is approved at most once.
CREATE UNIQUE INDEX idx_open_submission ON submissions(asked_by, subject_id, step_id)
    WHERE status IN ('pending', 'needs_review', 'appealed');
CREATE UNIQUE INDEX idx_approved_submission ON submissions(asked_by, subject_id, step_id)
    WHERE status = 'approved';
CREATE INDEX idx_capture_tokens_subject ON capture_tokens(asked_by, subject_id);

-- However a card leaves the hand (completed, discarded, removed, expired),
-- nothing can still be submitted or decided for it.
CREATE TRIGGER close_card_submissions
AFTER UPDATE OF closed_at ON game_card_instances
WHEN OLD.closed_at IS NULL AND NEW.closed_at IS NOT NULL
BEGIN
    UPDATE submissions SET status = 'cancelled', next_attempt_at = NULL
    WHERE asked_by = 'card' AND subject_id = NEW.id AND status IN ('pending', 'needs_review', 'appealed');
    DELETE FROM capture_tokens WHERE asked_by = 'card' AND subject_id = NEW.id AND used_at IS NULL;
END;
