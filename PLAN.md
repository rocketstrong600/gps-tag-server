# GPS Tag Server — Architecture & Implementation Plan

Living design and roadmap document for `gps-tag-server` (web backend + player/Gamemaster UI) and its integration with the custom EC21-AU + STM32 hardware box (`ec21-mainline-alpine`).

---

## 1. Current State (Implemented)

- **Server & Storage:** Axum 0.8 + Leptos 0.8 (SSR + WASM hydration), SQLite (WAL mode) via SQLx 0.9, `Config.toml` loader, hourly expired-session cleanup.
- **Auth:** Admin password login (`admin_session` cookie) and Player signup/login (`player_session` cookie) with Argon2 PIN hashing, name-or-phone login, and 6-digit phone confirmation sent by SMS through the comms queue (`dev_log_conf_codes` also prints codes to stderr, development only).
- **Games & Teams:** Game CRUD, single-active-game invariant, team management across `User` / `Admin` / `Auto` allocation rules (player create/join/switch/leave + admin create/delete/assign/auto-shuffle), and game lifecycle transitions (`Setup → Running ↔ Paused → Completed`).
- **Ledgers, Timed Effects & Game Log (M1 — implemented):** `box_holds` span ledger, `team_ledger` (`cash` & `time_secs` deltas + `starting_cash` + GM adjustment controls), pause-aware `timed_effects` + event-driven `EffectsManager` (`src/server/effects.rs`) with Curse Anonymity Until Expiry DTO projection, Gamemaster manual effects (`admin_create_timed_effect`, with player-facing `instructions` / `consequence`; manual curses must target one team), opponent cash hidden from players until the game completes (Gamemasters and Spectators see all cash), live-reordering `ScoreboardUI` (`src/ui/scoreboard.rs`), and unified filterable `GameLogUI` (`src/ui/game_log.rs`).
- **Live Updates (SSE):** Fine-grained `EventBus` (`src/server/events.rs`) exposed at `GET /api/events` with live DB-backed audience filtering (`All`, `Admins`, `AdminsAndSpectators`, `Game`, `Team`, `ExceptTeam`, `Player`) and a leak-free WASM `EventSource` context (`src/ui/events.rs`).
- **Spectator View (`/spectate` & `/spectate/:code`):** Per-game `spectator_code` generated at game creation (viewable & rotatable on `/admin/game/:id`), setting an `HttpOnly` `spectator_session` cookie so non-players can watch live `ScoreboardUI`, team rosters (`PublicPlayer` only), and active box GNSS/Pin 3/curse status (filtering out SMS) without leaking live box coordinates to Hunters.
- **Hardware Box & Rolling NFC (M2 — implemented):** Shared `crates/box-proto`, embedded `rumqttd` (`:1883`), live `BoxManager`, `gps-tag-box` (`armv7` + `wasmi 2.0.6` + ~54 KB `box_logic.wasm` + HTTP/SHA-256 OTA), rolling NFC `claim_code` synced to ST25DV16K on game start / claim / reconnect, and `/claim/:code` claim flow with pause-aware `tag_immunity_secs`. The `photo_tag_freeze_secs` game setting is stored but has no effect until M4 live capture lands.
- **Box Repo (`../gps-tag-box`):** Builds standalone from git dependencies (`box-proto` from this repo, `ec21-client` from `ec21-mainline-alpine`) pinned in its `Cargo.lock`; `cargo --config .cargo/local-deps.toml` builds against sibling checkouts instead. Its factory-default `assets/box_logic.wasm` is vendored from `crates/box-logic` by `scripts/update-logic-wasm.sh`.
- **Testing & Diagnostics:** Live end-to-end suites (`end2end/live_game.py` for multiplayer HTTP/SSE play, `end2end/live_box.py` for a loopback MQTT test box built from `gps-tag-box`'s `examples/test_box.rs`) plus dev-mode diagnostics (`src/api/dev.rs`, `src/ui/dev_bar.rs`).
- **Audio Split & Outbound Comms (M3 — implemented):** Piezo RTTTL jingles embedded inside `box_logic.wasm`, while VoLTE voice-call `.wav` packs are served from `audio_dir` (`GET /api/box/audio` + `/api/box/audio/{name}`) and cached by SHA-256 on the box's `/data/gps-tag-box/audio/`. Durable `comms_queue` + sequential MQTT worker dispatches SMS (`sms.send`) and VoLTE calls (`call.dial` + `call.play` + `call.hangup`) with automatic SMS fallback, player signup/resend/change-number SMS, GM Verify/Kick escape hatches, and `/admin` Comms Panel.
- **Card Packs, `CardView` & Card Studio (Phases 1–4 — implemented):** The pack schema/validator, disk storage, `CardView` and Studio UI live in the shared `crates/card-studio` crate (also runnable as a standalone Card Studio binary); `src/card_packs.rs`, `src/ui/card_view.rs` and `src/server/packs.rs` re-export it, with `src/server/pack_snapshot.rs` handling game snapshots. Self-contained TOML packs under `packs_dir` with built-in starter pack, safe HTTP asset/font serving, admin `.zip` import/export & multipart asset upload, proportional `CardView` + scoped `@font-face`, per-game pack selection + Curse Channel overrides + `merge_into` cross-pack merging on `/admin/game/:id`, atomic start-of-game SQLite snapshotting (`game_curse_channels`, `game_card_templates`, `game_cards`, `game_pack_assets`), and the 5-tab `/admin/packs` Card Studio (`Gallery`, `Cards`, `Templates`, `Channels & Meta`, `Assets & Fonts`).

---

## 2. Core Architectural Decisions

### Separate Timestamped Ledgers (No 1 Hz Game Loop)
Scores, economy, and timers are derived from **separate purpose-built timestamped ledgers** rather than a busy background tick loop or a single untyped god-table. Keeping each ledger focused preserves strict SQLite foreign keys and invariants while allowing all ledgers to be merged chronologically into a unified **live game log & post-game history timeline**:

1. **Box Hold Ledger (`box_holds` — implemented):** Exclusive ownership spans `(id, game_id, team_id, started_at, ended_at, start_reason, end_reason)`.
   - `start_reason` (`game_start`, `claim`, `resume`, `admin_override`) and `end_reason` (`claimed`, `paused`, `completed`, `admin_override`) keep true capture counts (`start_reason != 'resume'`) accurate across pauses and feed the post-game timeline.
   - Partial unique index `idx_one_open_hold_per_game` (`WHERE ended_at IS NULL`) guarantees at most one team holds The Box at any moment.
   - **Start / Claim / Resume:** Close any open span (`ended_at = MAX(started_at, now)`) and open a new span for the holding team at the exact same timestamp.
   - **Pause / Complete:** Close the open span while keeping `hunted_team_id` on `game_sessions` so **Resume** re-opens a span for the same team.
   - **Live UI:** Server sends `{ banked_secs, holding_since: Option<i64>, server_now }` on state changes; browsers adjust for clock skew and interpolate `banked_secs + (now - holding_since)` locally every second while `Running` (freezing automatically while `Paused` / `Completed`).
2. **Economy & Time-Adjustment Ledger (`team_ledger` — implemented):** Append-only accounting table for all `cash` and `time_secs` deltas:
   - `(id, game_id, team_id, currency ['cash' | 'time_secs'], delta, reason, source_type, source_id, created_at)`
   - Reused by challenge rewards, power-up purchases, curse time penalties, Radar penalties, and GM manual adjustments/refunds.
   - Derived totals: `cash = SUM(delta WHERE currency = 'cash')` and `score_secs = MAX(0, hold_secs + SUM(delta WHERE currency = 'time_secs'))` — keeping **Time** as the score and **Cash (`$`)** as the distinct economy resource.
   - **No time debt (implemented):** a time penalty is capped at the team's live score when it is written (`record_time_delta_tx`), so a team on 0 loses nothing and later holding time counts in full. The ledger stores the amount actually taken (noting the requested amount in `reason` when capped); the `MAX(0, …)` stays as a safety net.
3. **Pausable Timed Effects Ledger (`timed_effects` — implemented):** Finite countdown spans for every timed curse, power-up, and cooldown (*Fragile Box*, *Don't Move*, *40 Minute Mile*, *Stranded*, *Lethargy*, *Dowsing*, *Decoy*, *Projection*, *Radar* deadlines):
   - `(id, game_id, kind, effect_type, label, channel_key, target_team_id, source_team_id, params_json, duration_secs, remaining_secs, started_at, status ['active' | 'expired' | 'violated' | 'cancelled'], created_at, ended_at, instructions, consequence)` — `instructions` / `consequence` follow the same visibility as the curse identity.
   - Post-tag immunity is **not** a timed effect: it is derived from `box_holds` (running hold time since the latest non-resume capture) and `tag_immunity_secs`, so it freezes on pause and restarts on each capture. The schema's `immunity` kind is unused.
   - On **Pause**, one `UPDATE` banks elapsed time into `remaining_secs` and clears `started_at = NULL`; on **Resume**, one `UPDATE` sets `started_at = now`.
   - Driven by a single `Notify`-woken `EffectsManager` (`src/server/effects.rs`) sleeping until the next SQLite deadline (`MIN(started_at + remaining_secs)`), catching up automatically on restart and emitting `EffectsChanged` + `ScoresChanged` on expiry.
4. **Unified Game Log / Post-Game History (implemented):** `get_game_log` (`src/api/effects.rs`) & `GameLogUI` (`src/ui/game_log.rs`) compose `box_holds`, `team_ledger`, and `timed_effects` chronologically with role-based Curse Anonymity redaction while active and automatic reveal on expiry.

### Pause Semantics
- While `GameStatus::Paused`, players stay in `SessionState::GameRunning` and can inspect their cards, scores, map, and team state.
- Timers freeze visually and server-side, and all gameplay mutations reject requests unless `game.status == GameStatus::Running`.
- **Box offline during a pause (decided):** The Box keeps enforcing a running curse locally because it can't hear the pause. When it reconnects, the server corrects its buffered record using the pause windows (rebuilt from `box_holds` `paused` / `resume` spans): violations stamped inside a pause are dropped, and the curse is re-sent through `SyncCurses` with its end moved later by the paused time, re-armed with the card's warning countdown if The Box had already finished it. On a normal pause the server clears The Box's curses and re-sends them on resume.

### Notice-Gated Deadlines (decided)
- When a card's deadline comes with a notice to the target team (an `on_play` call or SMS, e.g. *Scrying*, *Radar*), the countdown waits until there is evidence the team should have seen it: the **earliest** of the SMS being sent successfully, the call being answered, or a team member's open app showing the prompt (the client acknowledges once the page is visible; an SSE push alone isn't evidence). *Radar* starts each Hunter team's countdown separately.
- `timed_effects` needs a "waiting for notice" state, distinct from paused, linked to the notice's `comms_queue` row.

### Fine-Grained SSE & Invalidation First
- Use lightweight invalidation events where clients refetch authorized `Resource`s—preventing accidental leaks of phone numbers, Hunted GPS, active curse details, or opponent hands. Current `ServerEvent`s (`src/models.rs`): `GameCreated`, `GameChanged`, `ActiveGameChanged`, `Handoff`, `ClaimCodeChanged`, `SpectatorCodeChanged`, `PacksChanged`, `PlayerChanged`, `TeamsChanged`, `RosterChanged`, `ScoresChanged`, `EffectsChanged`, `CommsChanged`, `BoxUpdated`, `Resync` (plus dev-only `DevPing`). The hand system will add `HandChanged`.
- Use targeted audiences for role-specific pushes:
  - `EventAudience::Admins` — GM evidence review queue, box diagnostics.
  - `EventAudience::Team { game_id, team_id }` — Hunted-only curse warnings, team challenge verdicts, private power-up results.
  - `EventAudience::ExceptTeam { game_id, excluded_team_id }` — Hunter-only **Radar** summons.

### Curse Visibility & Anonymity Until Expiry
Active curses in `timed_effects` and the live Game Log are redacted server-side per viewer until the curse ends (`status != 'active'`):
- **Cursed Team (`target_team_id`):** Sees the active curse type, rules, and timer, **but `source_team_id` (the curse giver) is anonymised** (`None`) until expiry.
- **Curse Giver (`source_team_id`):** Sees the active curse type, target team, and timer for curses they cast.
- **Other Player Teams:** Can see *that* a team currently has an active curse (e.g., an anonymised `"Active Curse"` badge/count), **without** seeing *which* curse it is or *who* cast it.
- **Gamemasters (Admins):** Always see full unredacted curse details and casters.
- **On Expiry / Completion / Violation:** Once the curse ends, both the curse identity and the curse giver are revealed publicly in the Game Log / post-game history.

### Dual-Cookie Safety
- Keep separate thin `#[server]` entrypoints for player vs. admin mutations (sharing `#[cfg(feature = "ssr")]` transaction helpers) so a browser holding both `admin_session` and `player_session` cookies never triggers the wrong authorization or side-effect path.

### Box Claiming, Physical Tag Lock & Offline Autonomy
- **Rolling NFC Claim Code:** Box claiming uses a rolling `claim_code` stored on `game_sessions` and written to the ST25DV16K as an NDEF URI (`https://<host>/claim/<code>`). The code rotates on game start and after every claim change (box skips redundant EEPROM writes when unchanged; server re-syncs latest code on reconnect).
- **Pull-Ribbon Pin 3 (GPIO 42) Tag Lock:** Pulling the pin out of The Box (Pin 3 falling / LOW with internal pull-up) immediately puts The Box into local **"Do Not Move" mode** (arms STM32 `move` guard + alert, even without LTE) to enforce physical tags. Disarms automatically on **pin reinsertion** (Pin 3 rising / HIGH).
- **Optional Photo-Tag Freeze Rule (`photo_tag_freeze_secs: Option<i64>` — setting only; needs M4):** Game-level option allowing Hunters to take a live in-app photo of the Hunted team holding The Box; once verified (AI / GM), the server dispatches a timed `DontMove` curse for X seconds so groups have a non-running way to tag safely.
- **Offline-Capable Box Execution & Store-and-Forward:** Because LTE can drop in dead zones, The Box runs timed curses (`FragileBox`, `DontMove`, `SpeedLimit`) and Pin 3 lock **autonomously** (warmup countdown → arm → record timestamped violations → auto-disarm on deadline). Discrete events are wrapped in `BoxEventEnvelope { event_id, occurred_at_unix, event }`, buffered to `/data/` on NAND when offline, and deduplicated by `event_id` on the server when reconnected.
- **WASM OTA Box Game Logic (`wasmi`):** Since `ec21d` and `ec21-boardd` expose a stable hardware surface, the on-box Rust host (`../gps-tag-box`) handles daemons, MQTT, and the `/data/` outbox while executing a ~54 KB `.wasm` game-logic bundle (`crates/box-logic`) via `wasmi 2.0.6` with fuel/memory sandboxing and HTTP+SHA-256 OTA hot-swap. See [`docs/BOX_WASM_ABI.md`](docs/BOX_WASM_ABI.md) for the full ABI spec and developer workflow.
- **Card Packs, Templates & Card Studio (`docs/CARD_PACKS.md` — authoring & snapshots implemented; `verify` / `effects` / `on_play` / `on_violation` are parsed and validated but not yet executed in play):**
  - Self-contained packs stored under `Config.toml`'s `packs_dir` (`packs/<pack_id>/{pack.toml, cards.toml, assets/}`) for easy text-editor authoring, Git versioning, and `.zip` sharing, paired with a browser **Card Studio** (`/admin/packs`) for uploading shared front/back artwork + fonts, tuning `%` text regions with CSS container-query font hints (`cqh`), and editing single-step or multi-checkpoint cards visually.
  - Enabled packs are **snapshotted into SQLite** on game start so live games and post-game history never break if a pack on disk is edited or removed.
  - Declarative TOML `verify` blocks (per card or per `[[cards.checkpoints]]` step, `any_order` or `sequential`) directly drive live capture widgets, Gemini Decisions API yes/no checks with per-check confidence limits + the live-capture check, player appeals, and Gamemaster escalation; declarative `effects`/`on_play`/`on_violation` cover standard cards while leaving a clean `wasmi` hook for bespoke mechanics. See [`docs/CARD_PACKS.md`](docs/CARD_PACKS.md).

---

## 3. Future Milestones & Boilerplate Systems

### M1 — Ledger Foundations (Box Holds, Economy, Timed Effects & Game Log) *(Done)*
- Completed: Game lifecycle transitions (`admin_start/pause/resume/complete_game`), `box_holds` ledger, `team_ledger` (`cash` & `time_secs` deltas + `starting_cash` + GM manual adjustments), pause-aware `timed_effects` hooked into pause/resume/complete with `EffectsManager` (`src/server/effects.rs`) and Curse Anonymity Until Expiry DTO projection, pause-aware `tag_immunity_secs`, live-reordering `ScoreboardUI`, and unified filterable `GameLogUI` across Admin, Player, and Spectator views.

### M2 — Shared `box-proto`, Embedded `rumqttd`, Box Host/WASM Runtime & Rolling NFC *(Done)*
- Completed: `crates/box-proto` (MQTT + `postcard` WASM ABI), `crates/box-logic` (`box_logic.wasm`), embedded `rumqttd` + `BoxManager`, `../gps-tag-box` with `wasmi 2.0.6` + OTA hot-swap (`GET /api/box/logic.wasm`), rolling NFC `claim_code` auto-synced on start/claim/reconnect, `/claim/:code` player claim flow, `tag_immunity_secs` & `photo_tag_freeze_secs` settings (the latter not yet enforced), and `/admin` `AdminBoxPanel`.

### M3 — Audio Split & Outbound SMS / Voice Call Queue *(Done)*
- Completed: RTTTL buzzer tunes embedded in `crates/box-logic`, server-hosted `.wav` sound packs (`audio_dir`, auto-synthesized default `alert_tone.wav`, `GET /api/box/audio/{name}` + manifest), SHA-256 content-addressed `/data/gps-tag-box/audio/` cache with 16 MiB LRU pruning on the box, `BoxCommand::{PlaceCall, PrefetchAudio}` wired to `ec21d` (`call.dial`, `call.play`, `call.hangup`), durable `comms_queue` + sequential worker with retry backoff & unanswered-call SMS fallback, player signup/resend/change-number SMS, GM **Verify / Kick Player** escape hatches, and `/admin` **SMS & Voice Calls** + **Sync Audio** controls.

### M3.5 — Align Card Schema, Settings & Ledger with the Game Rules *(Done)*
Fixes what already exists so M4 and M5 build in the right direction (from the December 2026 review of [`GPS_Tag_Rules_Example.md`](GPS_Tag_Rules_Example.md) against the codebase). Order: 1 → 2–4 → 5 → 6.

1. **Card schema & validator (`crates/card-studio`):**
   - [x] **Who can play a card, and on whom** (mirrors the Hunted / Hunter / Mixed headings): curses use `[cards.targeting] target = "hunted" | "hunter" | "any_team"` (the caster picks the team for `hunter` / `any_team`); power-ups add `used_by = "hunter" | "hunted" | "any"` and `target = "none"` (default) `| "hunted" | "hunter" | "any_team" | "all_hunters"`; challenges have no targeting. `can_backfire` stays as a curse-only opt-out.
   - [x] **Action recipients relative to the play:** replace the role-based `target` on actions with `to = "self" | "target" | "hunted" | "all_hunters"`. Defaults: `on_complete` / `on_choose` → `self`; `on_play` / `on_violation` / `on_expire` → `target`, run once per target team that failed (*Radar*). Fixes *Scrying*'s penalty landing on a new Hunted after a handoff.
   - [x] **One duration per job:** replace `targeting.duration_secs` with `deadline_secs` (time the target has to get proof approved; required exactly when a curse or power-up has `[cards.verify]`); effects keep their own `duration_secs`. Box curse effects gain `ends_on_violation` (default on for *Don't Move*, off for *Fragile Box* and *40 Minute Mile*).
   - [x] **Typed power-up effects:** `bearing` (*Dowsing*), `sector { sectors }` (*Echo*), `within_radius { radius_m }` (*Farsighted* / *Nearsighted*), `hotter_colder` (*Thermometer*, with `[cards.usage]`), `nearest_place { place_type }` (*Take-Out*), `swap_hands` (*Change of Plans*), `assign_challenge { input }` (*Not It*). *Decoy* gains `distance_m`; *Projection* / *Decoy* numbers become `number | { input = "key" }`, checked against `play_inputs`. *Radar* needs no new effect: `all_hunters` + deadline + `capture = "gps"`, `reviewer = "auto_gps"` with no `gps_rule` (any fresh fix), `share_evidence_with = "caster"`, and an `on_expire` penalty. Location power-ups all read **the signature** (the location The Box reports to Hunters, which *Decoy* / *Projection* move).
   - [x] **Fields by card type:** `rarity` optional (required for curses, warning elsewhere); `copies` is stock for challenges and curses (warning on power-ups); `cost_cash` for power-ups only; `badge` becomes an optional override — when unset the card shows its reward, an option range such as "$40–$100", or the power-up's price. Rewards add up: a checkpoint's `reward_cash` when that stop is approved, `economy` when the whole card is complete, plus the chosen option's `on_choose` and any `on_complete` actions.
   - [x] `GpsRuleSpec::Relative { kind }` becomes an enum instead of free text.
2. **Curse channels:** [x] add `clears_on_handoff` (built-in `box_movement` defaults on; both packs set it); [x] warn when a curse with a Box effect is in a channel without it; [x] snapshot it per game.
3. **Game settings & DB (one migration):** [x] `game_sessions` gains challenge hand limit (default 5), curse hand limit (default 3), optional power-up limit (default none) and an IANA time zone (default from `Config.toml` `time_zone`, checked at startup; tz database bundled via `jiff`), all set on `/admin/game/:id` during setup and locked once the game starts; `game_cards.rarity` becomes nullable (table rebuild); `game_curse_channels` gains `clears_on_handoff`. `{{current_time}}` will resolve at capture time in the game's time zone (wired up in M4).
4. **No time debt:** [x] `record_time_delta_tx` (`src/api/ledger.rs`) caps time penalties at the team's live score (see the ledger section); `admin_adjust_team_ledger` uses it now and reports when it capped; every future penalty must go through it. A fully waived penalty is still logged as a 0 entry.
5. **Card Studio:** [x] the card form changes with the card type (rarity and backfire for curses; "Stock" for challenges and curses; "Used by" and target for power-ups; target for curses; a deadline field when a curse or power-up has verification; the derived badge as a placeholder); quick-add recipes move to the new shapes; the Channels editor gets `clears_on_handoff`; the card list's "Rarity · ×copies" line follows the card type.
6. **Packs & docs:** [x] rewrite the starter pack's curses and power-ups; drop rarity and reward-matching badges from `packs/cairns-city` (its author pauses briefly); update `docs/CARD_PACKS.md` (examples, who can play / who receives, the signature, stock and discard, backfire eligibility, field reference).

Verification: unit tests for validation, recipients, backfire eligibility and the time cap; `cargo test`; both `cargo leptos` builds; both packs validate; a Playwright pass over the new Studio forms.

### M4 — Live Camera Capture, Media Uploads & AI + Gamemaster Verification *(Next)*
- **In-App Live Capture (`ui/camera.rs` — no file picker / gallery access):**
  - Uses `navigator.mediaDevices.getUserMedia` with an inline `<video autoplay playsinline>` viewfinder and rear/front camera toggle (`facingMode: "environment"` default, `"user"` for selfies).
  - **Photos:** Captures a frame from `<video>` via offscreen `<canvas>` → `toBlob("image/jpeg", 0.85)` (prevents gallery picking and auto-compresses large phone photos for LTE).
  - **Videos:** Records directly from the live `MediaStream` via `MediaRecorder` (`audio: true` for audio/video challenges like *traffic light beeping* / *busker*, with a max duration & bitrate cap).
  - Requires HTTPS on mobile browsers (same Secure Context requirement as Geolocation).
- **Upload Pipeline (`src/server/media.rs`):**
  - Opening the camera requests a short-lived, single-use `capture_token` bound to `(player_id, challenge_id)` to prevent replaying old uploads.
  - `POST /api/upload` (Axum multipart): validates `capture_token`, player auth, max file size, and image/video MIME types; writes to `uploads_dir` (from `Config.toml`); records metadata in `submissions`.
  - `GET /api/media/:id`: auth-gated file serving (only the submitting team and Gamemasters).
- **Decision AI Worker (`src/server/ai.rs`):**
  - Driven directly by each card's `[cards.verify]` spec ([`docs/CARD_PACKS.md`](docs/CARD_PACKS.md) §5): `card_studio::decision::questions` (already implemented) builds the request's `questions` map (one `noul` per check, the built-in `live-capture` check, and the optional `choice`), sent with the evidence and `context` as the shared input to `POST /v1beta/decisions` (`decision_model = "gemini-decision-2"` and the API key in `Config.toml`).
  - `card_studio::decision::evaluate` (already implemented) judges each answer against its pass / fail confidence limits and returns approve, reject or review. Missing answers, API errors and safety blocks (HTTP 400) go to review.
  - Stores every answer (question key, probability or chosen option, confidence, outcome, limits) with the model id, so limits can be retuned against real submissions.
  - Auto-approves, auto-rejects (with optional player **Appeal to Gamemaster**), or escalates to `needs_gm_review` (`events.emit_admins(...)`, showing private `gm_notes`).
- **UI:** Fullscreen/modal live camera viewfinder for challenge submissions; live GM review queue with inline image/video preview, each question's probability against its limits (the Decisions API gives no written reasoning), choice probabilities, `gm_notes`, and Approve/Reject (or pick-an-option) buttons.

### M5 — Card Packs, Card Studio, Economy, Curses & Power-Ups
Build out the full game systems from [`GPS_Tag_Rules_Example.md`](GPS_Tag_Rules_Example.md) on top of the [`docs/CARD_PACKS.md`](docs/CARD_PACKS.md) pack system:
- **Pack System & Card Studio (`/admin/packs`) *(Done)*:** `packs_dir` loader/writer, asset/font serving (`/api/packs/{pack_id}/assets/{*path}`), `.zip` import/export, reusable `CardView` renderer (`container-type: size` + `cqh` font hints), full 5-tab `/admin/packs` Card Studio, per-game pack toggles + Curse Channel overrides & `merge_into` merging, and immutable SQLite start-of-game snapshots (`game_curse_channels`, `game_card_templates`, `game_cards`, `game_pack_assets`).
- **Decks, Inventory & Risky Curse Shop:** Challenge categories (*Tourist*, *Bridge Troll*, *Get to work*, *Do I know you?*, *New Me*, *Treasure Hunt*), numeric card `rarity` (`1..=100`), team cash balance, challenge hand, curse & power-up inventory, and the **Risky Curse Shop** (spend any amount `>= min_curse_cost`; higher spend shifts the draw probability distribution toward rarer curses while increasing self-curse backfire probability — contrasting with risk-free curse rewards from hard challenges). Before buying, the shop shows the likely rarity and backfire chance for the chosen spend.
  - **Stock & discard (decided):** challenge and curse `copies` are a finite per-game stock — a card another team holds can't be drawn. Completed challenges and used curses go to a per-deck discard pile, reshuffled into the draw pile when it runs out. The Curse Shop's odds come from the live draw pile, not the pack's starting counts. Power-ups are bought from an unlimited shop (`copies` / `rarity` / `can_backfire` don't apply to them).
  - **Backfires** only draw curses that can hit the buyer's current role (curse `target`), and never cards with `can_backfire = false`.
- [ ] Give each team separate limits for curse cards and challenge cards held in its hand. The Gamemaster configures each limit per game, including an optional power-up limit (unlimited by default), A limit only blocks drawing and buying: cards granted by rewards or other cards (`draw_cards`, `grant_curse_card`) are always added, even past the limit, and the team then can't draw or buy that type again until it's back below the limit. Show both counts and limits in the hand view.
- [ ] Link card-backed effects in “Active on Your Team” to a readable view of the original card from the game snapshot. Preserve the viewer’s existing visibility permissions.
- **Tag-Triggered Mandatory Challenge Lock:** Whenever a tag/claim transfers The Box, every other Hunter team must pick a card from their challenge hand and lock it as a **mandatory challenge** — they are blocked from claiming The Box (`claim_box_with_code` / `/claim/:code`) until that challenge is verified complete. This disperses clustered Hunters across the city (since many challenges require traveling somewhere) while rewarding hand-management strategy (holding an easy/nearby card in reserve as a quick unlock).
- **Curse Channels & Per-Channel Cooldowns (Configurable per Game):** Curses belong to pack-defined channels (`[channels.*]` in `pack.toml`, e.g. `"Box Movement"`, `"Photo & Task"`, `"Disruption"`) with user-friendly names, `applies_to` (`"hunted"` default | `"all"` | `"none"` — GM-overridable per game on Setup to suit small vs. large games), `max_active`, and pause-aware per-channel `cooldown_secs` tracked via `timed_effects` — preserving cross-channel combos with clear Ready / Active (anonymised) / Cooling Down status rows in the player UI and Cast Modal. Channels and per-game overrides are already snapshotted (`game_curse_channels`); `max_active` and `cooldown_secs` are not yet enforced.
- **Handoff Clears Box Movement Restrictions:** When The Box changes hands, cancel any active Box Movement channel curse on the old Hunted team and its channel cooldown (and disarm the matching guard on The Box), so the new Hunted never inherit movement restrictions. Claims currently leave existing effects untouched.
- **Curse Anonymity Until Expiry:** Server-side DTO projection redacts active curses so other teams only see that a team is cursed (not *what* curse or *who* cast it), the cursed team sees the curse details but not the caster, and the caster/GM see full details — revealing both the curse and caster in the Game Log once the curse expires.
- **Hardware-Backed Hunted Curses:**
  - *Fragile Box:* Warning countdown + buzzer cue → arm STM32 `shock` guard → IMU violation triggers penalty + alert.
  - *Don't Move:* Warning countdown → arm STM32 `move` guard (captures at-rest pose) → motion event triggers penalty.
  - *40 Minute Mile:* Rolling average of GNSS `speed_mps` over N seconds to avoid GPS-jitter false positives.
  - *Stranded:* Honor-system / GM-monitored road-crossing restriction.
- **Other Curses:** *Lethargy* (block Hunter power-ups), *Not It*, *Paparazzi*, *Floor is Lava*, and inventory-slot curse card.
- **Power-Ups:**
  - *Hunter:* *Dowsing* (bearing), *Echo* (sector grid), *Scrying* (prompt Hunted photo), *Farsighted* / *Nearsighted* (radius check), *Thermometer* (hotter/colder with cooldown & press count), *Take-Out* (nearest restaurant lookup).
  - *Hunted:* *Decoy* (synthetic moving signature overriding reported box coordinates for Hunter intel), *Projection* (offset reported signature), *Radar* (`ExceptTeam` SSE + SMS summon requiring Hunters to report phone GPS before deadline).
  - *Mixed:* *Change of Plans* (swap hands with another team).

### M6 — Browser Geolocation, Map UI & Field Readiness
- **Player Geolocation (`ui/geo.rs` + `api/location.rs`):** WASM wrapper around `navigator.geolocation.getCurrentPosition` for *Radar*, *Thermometer*, *Dowsing*, and distance checks.
- **Mobile Player HUD (`SwipeTabs` — implemented):** Reusable native CSS Scroll-Snap `SwipeTabs` (`src/ui/swipe_tabs.rs`) with synced `.bottom-nav` / `.tab-bar`; `GameRunningUI` currently has `Status` and `Feed` panes, with Shop and Hand panes to follow M5.
- **Deployment & Ops:**
  - `Config.toml` `dev_mode = false` production guard (already implemented): enforces strong admin & MQTT credentials, `https://` `public_base_url`, `Secure` cookies, disabled stderr code logs, private-interface `mqtt_bind`, and separate private/WireGuard `box_base_url` for box OTA & WAV downloads.
  - HTTPS reverse proxy (e.g., Caddy / Cloudflare Tunnel) for player browsers (required for Geolocation & `getUserMedia` camera) + WireGuard tunnel between box and server for encrypted/authenticated MQTT, WASM OTA, and WAV packs (optionally adding Ed25519 OTA bundle signatures).
  - Structured logging with `tracing` + `tracing-subscriber` (the server still logs with `eprintln!`; `gps-tag-box` already uses `tracing`).
  - `game.db*` and `uploads/` are already ignored in `.gitignore`.

---

## 4. Open Design Questions

- [x] **Post-Tag Grace / Immunity Period:** Implemented as configurable `tag_immunity_secs` on `game_sessions` (pause-aware running time; rejects claims on `/claim/:code` until elapsed). Still need to pick a default field value (currently `0`).
- [ ] **Tag-Triggered Mandatory Challenge Edge Cases:** (1) Does the *previously* Hunted team (just tagged) also get a mandatory challenge lock, or only the other Hunter teams? (2) If a locked team's hand is empty, auto-draw a challenge? (3) If another tag occurs before a team finishes its current mandatory challenge, keep the existing lock or replace/stack? (4) What if every challenge is in someone's hand, so nothing can be drawn?
- [ ] **Economy & Rule Tuning:** Starting cash (currently defaults to `0`), challenge cash/card rewards, default `photo_tag_freeze_secs`, and curse channel cooldown defaults.
- [ ] **IMU Calibration Defaults:** Real-world walking/backpack thresholds (`accel_mg`, `gyro_dps`, `debounce_ms`) for *Fragile Box*, *Don't Move*, and Pin 3 ribbon-lock settle delay.
- [x] **On-Box Host Repo Location:** Decided — sibling repo `../gps-tag-box` sharing `crates/box-proto` (with `crates/box-logic` WASM guest inside `gps-tag-server`).
