-- M5: evidence submissions, the Decision Model's answers about them, and the
-- single-use tokens that let a phone upload them.

-- Opening the camera issues a token for one checkpoint of one hand card. The
-- upload spends it, so an old recording can't be replayed into a later draw.
CREATE TABLE capture_tokens (
    token TEXT PRIMARY KEY NOT NULL,
    game_id INTEGER NOT NULL,
    team_id INTEGER NOT NULL,
    instance_id INTEGER NOT NULL,
    -- 'default' for a card with a single verify step.
    checkpoint_id TEXT NOT NULL,
    player_id INTEGER NOT NULL REFERENCES players(id) ON DELETE CASCADE,
    created_at INTEGER NOT NULL DEFAULT (unixepoch()),
    expires_at INTEGER NOT NULL CHECK (expires_at > created_at),
    used_at INTEGER CHECK (used_at IS NULL OR used_at >= created_at),
    FOREIGN KEY (game_id, team_id, instance_id) REFERENCES game_card_instances(game_id, team_id, id) ON DELETE CASCADE
);
CREATE INDEX idx_capture_tokens_instance ON capture_tokens(instance_id);

-- One attempt at one checkpoint. Statuses:
--   pending       waiting for the Decision Model (or a GPS or honor check)
--   needs_review  in the Gamemaster's queue: the model was unsure, the call
--                 failed, or the card is reviewed by the Gamemaster only
--   appealed      the team appealed an automatic rejection; in the queue
--   approved, rejected
--   cancelled     the card left the hand before a decision
CREATE TABLE submissions (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    game_id INTEGER NOT NULL,
    team_id INTEGER NOT NULL,
    instance_id INTEGER NOT NULL,
    checkpoint_id TEXT NOT NULL,
    -- Kept when a player is removed, so the team's history stays whole.
    player_id INTEGER REFERENCES players(id) ON DELETE SET NULL,
    capture TEXT NOT NULL CHECK (capture IN ('photo', 'video', 'audio', 'gps', 'text', 'none')),
    status TEXT NOT NULL DEFAULT 'pending'
        CHECK (status IN ('pending', 'needs_review', 'appealed', 'approved', 'rejected', 'cancelled')),
    created_at INTEGER NOT NULL DEFAULT (unixepoch()),

    -- The recording, under uploads_dir, as the phone captured it. The size,
    -- length and frame rate are what the camera really delivered, so the
    -- capture settings can be retuned against real phones.
    media_path TEXT UNIQUE,
    mime_type TEXT,
    bytes INTEGER CHECK (bytes IS NULL OR bytes > 0),
    width INTEGER CHECK (width IS NULL OR width > 0),
    height INTEGER CHECK (height IS NULL OR height > 0),
    duration_ms INTEGER CHECK (duration_ms IS NULL OR duration_ms >= 0),
    frame_rate REAL CHECK (frame_rate IS NULL OR frame_rate > 0),
    text_answer TEXT,
    -- What the team typed that a photo or clip shows, for `label_prompt` cards.
    label TEXT CHECK (label IS NULL OR capture IN ('photo', 'video', 'audio')),
    -- A fix taken with the submission, for `require_gps` and `auto_gps` cards.
    lat REAL CHECK (lat IS NULL OR lat BETWEEN -90 AND 90),
    lon REAL CHECK (lon IS NULL OR lon BETWEEN -180 AND 180),
    accuracy_m REAL CHECK (accuracy_m IS NULL OR accuracy_m >= 0),
    located_at INTEGER,

    -- The Decision Model call, retried with backoff while pending.
    decision_model TEXT,
    -- The response's usage.total_input_tokens, to watch cost and capture size.
    input_tokens INTEGER CHECK (input_tokens IS NULL OR input_tokens >= 0),
    attempts INTEGER NOT NULL DEFAULT 0 CHECK (attempts >= 0),
    next_attempt_at INTEGER,
    last_error TEXT,

    -- Who settled it. The GM uses a shared login, so 'gm' names the role.
    decided_by TEXT CHECK (decided_by IN ('ai', 'gm', 'gps', 'honor')),
    decided_at INTEGER CHECK (decided_at IS NULL OR decided_at >= created_at),
    -- The `[verify.choice]` option applied, if any.
    option_id TEXT,
    -- A short reason the team sees with a rejection.
    reason TEXT,
    appealed_at INTEGER CHECK (appealed_at IS NULL OR appealed_at >= created_at),

    CHECK ((media_path IS NULL) = (mime_type IS NULL) AND (media_path IS NULL) = (bytes IS NULL)),
    CHECK ((capture IN ('photo', 'video', 'audio')) = (media_path IS NOT NULL)),
    CHECK ((capture = 'text') = (text_answer IS NOT NULL)),
    CHECK ((lat IS NULL) = (lon IS NULL) AND (lat IS NULL) = (located_at IS NULL)),
    CHECK (capture <> 'gps' OR lat IS NOT NULL),
    CHECK ((status IN ('approved', 'rejected')) = (decided_by IS NOT NULL)),
    CHECK ((decided_by IS NULL) = (decided_at IS NULL)),
    CHECK (status <> 'appealed' OR appealed_at IS NOT NULL),
    FOREIGN KEY (game_id, team_id, instance_id) REFERENCES game_card_instances(game_id, team_id, id) ON DELETE CASCADE
);
-- A checkpoint has at most one attempt in flight, and is approved at most once.
CREATE UNIQUE INDEX idx_open_submission ON submissions(instance_id, checkpoint_id)
    WHERE status IN ('pending', 'needs_review', 'appealed');
CREATE UNIQUE INDEX idx_approved_submission ON submissions(instance_id, checkpoint_id)
    WHERE status = 'approved';
CREATE INDEX idx_submissions_due ON submissions(next_attempt_at) WHERE status = 'pending';
CREATE INDEX idx_submissions_review ON submissions(game_id, created_at) WHERE status IN ('needs_review', 'appealed');
CREATE INDEX idx_submissions_team ON submissions(game_id, team_id, created_at DESC);

-- Every answer, with the limits it was judged against, so limits can be
-- retuned against real submissions. The model is on the submission.
CREATE TABLE decision_answers (
    submission_id INTEGER NOT NULL REFERENCES submissions(id) ON DELETE CASCADE,
    question_key TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('noul', 'choice')),
    -- noul: the probability of yes, judged against the pass and fail limits.
    p_yes REAL CHECK (p_yes IS NULL OR p_yes BETWEEN 0 AND 1),
    pass_confidence REAL,
    fail_confidence REAL,
    -- choice: the chosen option and every option's probability.
    choice TEXT,
    probabilities_json TEXT CHECK (probabilities_json IS NULL OR json_valid(probabilities_json)),
    min_confidence REAL,
    confidence REAL NOT NULL CHECK (confidence BETWEEN 0 AND 1),
    -- For a choice, 'pass' means the chosen option cleared min_confidence.
    outcome TEXT NOT NULL CHECK (outcome IN ('pass', 'fail', 'unsure')),
    CHECK (kind <> 'noul' OR (p_yes IS NOT NULL AND pass_confidence IS NOT NULL AND fail_confidence IS NOT NULL)),
    CHECK (kind <> 'choice' OR (choice IS NOT NULL AND min_confidence IS NOT NULL AND outcome <> 'fail')),
    PRIMARY KEY (submission_id, question_key)
);

-- Approvals record the submission that earned them; NULL for a Gamemaster's
-- Mark complete.
ALTER TABLE checkpoint_approvals ADD COLUMN submission_id INTEGER REFERENCES submissions(id) ON DELETE SET NULL;

-- However a card leaves the hand (completed, discarded, removed, expired),
-- nothing can still be submitted or decided for it.
CREATE TRIGGER close_card_submissions
AFTER UPDATE OF closed_at ON game_card_instances
WHEN OLD.closed_at IS NULL AND NEW.closed_at IS NOT NULL
BEGIN
    UPDATE submissions SET status = 'cancelled', next_attempt_at = NULL
    WHERE instance_id = NEW.id AND status IN ('pending', 'needs_review', 'appealed');
    DELETE FROM capture_tokens WHERE instance_id = NEW.id AND used_at IS NULL;
END;
