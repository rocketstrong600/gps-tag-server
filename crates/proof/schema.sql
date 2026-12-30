-- The tables Proof reads and writes, after Flow's. A game copies this into its
-- first migration and adds its own beside it.

-- Permission to send one recording, given as the camera opens.
CREATE TABLE capture_tokens (
    token TEXT PRIMARY KEY NOT NULL,
    game_id INTEGER NOT NULL REFERENCES game_sessions(id) ON DELETE CASCADE,
    team_id INTEGER NOT NULL REFERENCES teams(id) ON DELETE CASCADE,
    -- What the proof is for: the part of the game that asks, the number it
    -- knows it by, and which step of it.
    asked_by TEXT NOT NULL,
    subject_id INTEGER NOT NULL,
    step_id TEXT NOT NULL,
    player_id INTEGER NOT NULL REFERENCES players(id) ON DELETE CASCADE,
    created_at INTEGER NOT NULL DEFAULT (unixepoch()),
    expires_at INTEGER NOT NULL CHECK (expires_at > created_at),
    used_at INTEGER CHECK (used_at IS NULL OR used_at >= created_at),
    -- Uploads under way on this token, and when the last one began.
    sending INTEGER NOT NULL DEFAULT 0 CHECK (sending >= 0),
    sending_at INTEGER
);
CREATE INDEX idx_capture_tokens_subject ON capture_tokens(asked_by, subject_id);

CREATE TABLE submissions (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    game_id INTEGER NOT NULL REFERENCES game_sessions(id) ON DELETE CASCADE,
    team_id INTEGER NOT NULL REFERENCES teams(id) ON DELETE CASCADE,
    asked_by TEXT NOT NULL,
    subject_id INTEGER NOT NULL,
    step_id TEXT NOT NULL,
    -- Kept when a player is removed, so the team's history stays whole.
    player_id INTEGER REFERENCES players(id) ON DELETE SET NULL,
    capture TEXT NOT NULL CHECK (capture IN ('photo', 'video', 'audio', 'gps', 'text', 'none')),
    status TEXT NOT NULL DEFAULT 'pending'
        CHECK (status IN ('pending', 'needs_review', 'appealed', 'approved', 'rejected', 'cancelled')),
    created_at INTEGER NOT NULL DEFAULT (unixepoch()),

    -- The recording, under uploads_dir, as the phone captured it. The size,
    -- length and frame rate are what the camera really delivered.
    media_path TEXT UNIQUE,
    mime_type TEXT,
    bytes INTEGER CHECK (bytes IS NULL OR bytes > 0),
    width INTEGER CHECK (width IS NULL OR width > 0),
    height INTEGER CHECK (height IS NULL OR height > 0),
    duration_ms INTEGER CHECK (duration_ms IS NULL OR duration_ms >= 0),
    frame_rate REAL CHECK (frame_rate IS NULL OR frame_rate > 0),
    text_answer TEXT,
    -- What the team typed that a photo or clip shows, for a `label_prompt`.
    label TEXT CHECK (label IS NULL OR capture IN ('photo', 'video', 'audio')),
    -- Where they were, for `require_gps` and `auto_gps`.
    lat REAL CHECK (lat IS NULL OR lat BETWEEN -90 AND 90),
    lon REAL CHECK (lon IS NULL OR lon BETWEEN -180 AND 180),
    accuracy_m REAL CHECK (accuracy_m IS NULL OR accuracy_m >= 0),
    located_at INTEGER,

    -- The Decision Model call, retried with backoff while pending.
    decision_model TEXT,
    input_tokens INTEGER CHECK (input_tokens IS NULL OR input_tokens >= 0),
    attempts INTEGER NOT NULL DEFAULT 0 CHECK (attempts >= 0),
    next_attempt_at INTEGER,
    last_error TEXT,

    -- Who settled it. Gamemasters share a login, so 'gm' names the role.
    decided_by TEXT CHECK (decided_by IN ('ai', 'gm', 'gps', 'honor')),
    decided_at INTEGER CHECK (decided_at IS NULL OR decided_at >= created_at),
    -- The choice option applied, if any.
    option_id TEXT,
    -- A short reason the team sees with a rejection, or what came of an
    -- approval.
    reason TEXT,
    appealed_at INTEGER CHECK (appealed_at IS NULL OR appealed_at >= created_at),
    -- An automatic rejection can be appealed until then.
    appeal_until INTEGER,

    CHECK ((media_path IS NULL) = (mime_type IS NULL) AND (media_path IS NULL) = (bytes IS NULL)),
    CHECK ((capture IN ('photo', 'video', 'audio')) = (media_path IS NOT NULL)),
    CHECK ((capture = 'text') = (text_answer IS NOT NULL)),
    CHECK ((lat IS NULL) = (lon IS NULL) AND (lat IS NULL) = (located_at IS NULL)),
    CHECK (capture <> 'gps' OR lat IS NOT NULL),
    CHECK ((status IN ('approved', 'rejected')) = (decided_by IS NOT NULL)),
    CHECK ((decided_by IS NULL) = (decided_at IS NULL)),
    CHECK (status <> 'appealed' OR appealed_at IS NOT NULL)
);
-- A step has at most one attempt in flight, and is approved at most once.
CREATE UNIQUE INDEX idx_open_submission ON submissions(asked_by, subject_id, step_id)
    WHERE status IN ('pending', 'needs_review', 'appealed');
CREATE UNIQUE INDEX idx_approved_submission ON submissions(asked_by, subject_id, step_id)
    WHERE status = 'approved';
CREATE INDEX idx_submissions_due ON submissions(next_attempt_at) WHERE status = 'pending';
CREATE INDEX idx_submissions_review ON submissions(game_id, created_at) WHERE status IN ('needs_review', 'appealed');
CREATE INDEX idx_submissions_team ON submissions(game_id, team_id, created_at DESC);

-- What the Decision Model said, a row per question.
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
