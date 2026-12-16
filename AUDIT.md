# GPS Tag system audit

**17 December 2026 · Static review of the server, shared crates and hardware box**

**Recommendation — hold competitive deployment.** The first outgoing call can stop Pin 3 and GNSS updates. A public API exposes player phone numbers. Hardware acknowledgements and offline delivery can report success before the intended operation completes. These issues affect privacy, physical tag enforcement and the evidence used to determine scores.

## Scope and evidence

This review covers the working trees as inspected, including uncommitted code. No builds, tests, migrations, deployments, process changes or hardware operations were performed. Runtime timing, actual network exposure, installed credentials and generated WASM compatibility remain unverified. Findings describe source-level behavior or plausible failure sequences, with conditional impacts identified below.

| Path prefix | Absolute root |
|---|---|
| `server/` | `/home/ethan/Development/Rust/gps-tag-server/` |
| `box/` | `/home/ethan/Development/Rust/gps-tag-box/` |
| `ec21/` | `/home/ethan/Development/Mixed/ec21-mainline-alpine/rust/crates/` |

Design references include `/home/ethan/Downloads/Wide Game.md:3–14,103–117`, `server/PLAN.md:42–63`, `server/docs/BOX_WASM_ABI.md:78–119,128–151` and the EC21 protocol and client sources cited below. Line numbers refer to the reviewed working trees.

## 1. Critical bugs and deployment risks

### C1. Outgoing calls disable other modem events — Critical

`box/src/runner.rs:158–159,766–776` · `ec21/ec21-client/src/lib.rs:172–185` · `ec21/ec21-proto/src/lib.rs:272–277`

The runner initially subscribes to all modem topics, including calls. The call handler then subscribes to only `Topic::Call` on the same connection. The EC21 client explicitly documents that each subscription replaces the daemon's topic set. Dropping the call receiver does not restore the prior set.

After the subscription succeeds, even a failed dial can leave the runner without GPIO, GNSS, SMS, registration, data and time updates until resubscription. A pulled ribbon can go unnoticed and speed enforcement can stop.

**Fix:** Subscribe once per connection. Obtain the call task's receiver using `self.d.modem.events()` before dialing.

### C2. Public player lookup exposes phone numbers — Critical

`server/src/api/auth.rs:312–326`

The exported `get_player(player_id)` server function returns a name, phone number, confirmation status, game and team for an arbitrary numeric ID. It checks neither identity nor game membership. This includes historical games.

**Fix:** Remove the endpoint if unused. Otherwise require admin access or derive the requested identity from the authenticated session. Return a public roster projection wherever phone numbers are unnecessary.

### C3. MQTT controls hardware and OTA without independent authentication — Critical if exposed

`server/src/server/config.rs:20–27,35–48` · `server/src/server/mqtt.rs:110–136,418–435` · `box/src/mqtt.rs:37–43,67–81` · `box/src/wasm_host.rs:258–271,307–315`

First-run configuration uses predictable admin and broker credentials and binds MQTT on all interfaces. Broker TLS is disabled, an empty username disables authentication, and the inspected configuration provides a shared credential without visible per-box topic permissions. ACK correlation checks only the request ID. This channel carries GPS, SMS, NFC, calls and commands.

The expected OTA digest travels with the download URL. SHA-256 detects corruption but cannot establish publisher identity if the command channel is compromised. Actual exposure depends on provisioning and network isolation.

**Fix:** Require production credentials, protect transport, isolate broker access, enforce per-device topic permissions and match ACKs to both box and request. Authenticate releases with a pinned signing key.

### C4. Hardware failures can receive successful ACKs — Critical

`server/crates/box-logic/src/lib.rs:443–471,573–587` · `box/src/runner.rs:244–268,305–344` · `server/src/server/mqtt.rs:220–239` · `server/src/api/ledger.rs:364–368`

The guest emits a hardware action followed by success. The host logs daemon failures and continues to the ACK. Guard reconciliation caches the requested configuration before hardware confirmation, so a transient failure can suppress retries. NFC rotation commits before best-effort synchronization. A failed write can leave the physical tag permanently stale until a later sync.

**Fix:** Track desired and confirmed state separately. Have the host report actual execution results, verify NFC readback and retry outstanding state changes independently of reconnects.

### C5. Persistent events are removed before confirmed delivery — Critical

`box/src/runner.rs:574–594` · `box/src/mqtt.rs:136–147` · `box/src/outbox.rs:11,55–100` · `server/src/server/mqtt.rs:38–64`

The box pops an event when rumqttc accepts a local publish request. A restart before delivery can lose the event. Server deduplication and recent history are in memory. The outbox also evicts the oldest event at 1,000 entries, logs persistence failures, rewrites the full queue on every change and lacks an explicit durability barrier.

**Fix:** Store events durably on the server with a unique box/event identity. Return an application receipt after commit and retain local events until receipt. Use a journal or transactional spool, surface overflow and disk failures, and compact periodically.

## 2. Security and anti-cheat

### S1. Confirmation can verify a replacement phone number — High

`server/src/api/auth.rs:138–153,169–199`

The code is read and compared before a separate update by player ID. A concurrent number change can replace the destination between those steps. The change path also queues SMS without checking whether its conditional update affected a row.

**Fix:** Confirm with one conditional update matching player, current code and unconfirmed status. Require one affected row for both operations and bind queued verification to the current number revision.

### S2. Verification SMS cooldown is bypassable — High

`server/src/api/auth.rs:35–74,169–199,210–258` · `server/src/server/comms.rs:51–73`

Concurrent resends can pass the same timestamp check before either enqueue. Number changes can issue another code for the same number without the cooldown. Registration has no shared issuance limit. The current query counts unrelated SMS and queued messages irrespective of delivery status.

**Fix:** Centralize issuance, normalize destinations, reserve cooldown and enqueue atomically, limit by player and destination, and invalidate superseded jobs. Distinguish verification messages from other SMS.

### S3. Logs contain verification codes and phone numbers — High

`server/src/api/auth.rs:64–71,192–199,246–250` · `box/src/runner.rs:778,835,862`

Registration, change and resend paths print codes to stderr. Number changes and voice calls log full destinations. Service logs may retain these beyond the intended verification window.

**Fix:** Remove codes from production logs and redact destinations. Require explicit development-only configuration for any local verification fallback.

### S4. Spectator events can expose the rolling NFC URI — High, conditional

`box/src/runner.rs:552–565` · `server/crates/box-logic/src/lib.rs:192–198` · `server/crates/box-proto/src/lib.rs:216–222` · `server/src/api/spectator.rs:94–121`

On an NFC-written event, the runner debug-formats the NDEF records. The guest forwards the summary. Spectator filtering excludes only incoming SMS. If the readback contains the current claim URI, the spectator response can disclose the code. Which physical writes trigger this event was not tested.

**Fix:** Use an explicit spectator event allowlist with public fields only. Expose generic NFC status without record contents.

### S5. A player with spectator credentials can see live coordinates — High if forbidden by game policy

`server/src/api/spectator.rs:35–58,94–121,128–156,173–186` · `server/src/server/events.rs:168–175` · `server/src/server/cookies.rs:9–13`

A valid spectator code independently grants live fixes for the active game, including in a browser with a Hunter session. No unauthenticated web endpoint returning live coordinates was identified.

**Fix:** Define who may see precise live positions. Consider delayed spectator data, individual revocable access or GM-only live fixes. Browser cookie checks alone cannot prevent sharing across devices.

### S6. HTTP and SSE disagree on player session expiry — Medium

`server/src/api/auth.rs:329–344,370–380` · `server/src/server/events.rs:129–143` · `server/src/server/cookies.rs:13,20–29` · `server/src/main.rs:33–45`

HTTP player lookup lacks the age check used by SSE and admin authentication. An expired token can remain valid until hourly cleanup or longer after cleanup failure. Cookies have HttpOnly and SameSite=Lax but lack Secure.

**Fix:** Share explicit role and expiry predicates across authentication paths and set Secure for HTTPS deployments.

### S7. Login and six-digit verification attempts lack limits — High

`server/src/api/auth.rs:13–17,35–48,84–117,138–153,397–411`

The inspected handlers lack verification expiry, failed-attempt accounting and login throttling. Registration accepts an unchecked PIN before Argon2 hashing.

**Fix:** Enforce server-side input bounds, verification expiry and attempt limits. Bound concurrent password hashing and rate-limit registration and authentication.

### S8. Claim code consumption is atomic but eligibility checks can go stale — High

`server/src/api/ledger.rs:293–368` · `server/src/api/games.rs:233–257` · `server/migrations/20261205111114_init.sql:54–67`

The conditional code rotation correctly prevents two claims consuming the same code. Player confirmation, membership, active game, current holder and immunity are read before the transaction. The write checks running status and code but omits active status and current membership. Separate foreign keys do not guarantee team and game correspondence.

**Fix:** Acquire write ownership, validate all prerequisites against the same state, and retain compare-and-roll. Bind team membership, game identity and active status to the mutation.

### S9. Download origins and URL components need validation — High if commands are compromised

`box/src/wasm_host.rs:310–331,357–390` · `server/src/server/audio.rs:39–54,69–75` · `server/src/api/boxes.rs:37–45`

The HTTP downloader accepts arbitrary hosts and ports and interpolates authority and path directly into request text. Audio validation rejects ordinary slash, backslash and double-dot traversal, but URL-sensitive characters remain and filenames are interpolated without encoding. Symlinks can escape the configured directory if less-trusted users can populate it.

**Fix:** Restrict trusted origins, reject control characters and malformed authorities, encode path segments, constrain filenames and prevent symlink escapes where applicable.

## 3. Concurrency, persistence and runtime reliability

### R1. Lifecycle and team mutations can overwrite newer state — High

`server/src/api/games.rs:265–304,332–360,368–400` · `server/src/api/teams.rs:167–208,233–260`

Status checks precede transactions. Subsequent updates commonly match only the ID. A stale pause can overwrite completion, or a setup-only team change can race game start. WAL serializes writers without preserving earlier reads outside the transaction.

**Fix:** Use conditional state transitions with expected status, check affected rows and perform dependent ledger and roster changes within the same write transaction.

### R2. Pause consumes tag immunity — High

`server/PLAN.md:42–44` · `server/src/api/ledger.rs:200–223` · `server/src/api/games.rs:343–347,379–399`

Excluding resume holds still leaves paused wall time in the immunity calculation. A team with 100 seconds remaining loses all immunity during a five-minute pause.

**Fix:** Measure elapsed running time since capture or adjust a persisted deadline on resume.

### R3. Bounded MQTT channels can create a circular wait — High, timing-dependent

`box/src/mqtt.rs:56–58,64–92` · `box/src/runner.rs:173–210,581–594` · `box/src/main.rs:11`

The polling task awaits application signal capacity while the runner can await MQTT request capacity during backlog flushing. If both queues fill, neither side can drain the other. Reconnect subscription also awaits capacity inside the polling task. A stalled runner cannot check in with HangGuard.

**Fix:** Keep polling independent of application processing, supervise bounded dispatch, and drain the outbox incrementally with explicit backpressure handling.

### R4. Command side effects can interleave or repeat — High

`box/src/runner.rs:197–199,235–244,638–743` · `box/src/mqtt.rs:67–79` · `server/src/server/mqtt.rs:275–324`

Each command spawns a task. The WASM lock protects guest execution only. Hardware actions can finish out of order, including old NFC writes after newer rotations. Concurrent calls, duplicate messages and overlapping OTA operations are possible.

**Fix:** Serialize conflicting hardware operations, use monotonic NFC revisions, bound task creation and retain completed request outcomes for duplicate delivery.

### R5. WASM recovery and OTA lose enforcement state — High

`box/src/wasm_host.rs:228–244,268–281` · `box/src/runner.rs:216–241,903–919` · `server/crates/box-logic/src/lib.rs:110–146` · `server/docs/BOX_WASM_ABI.md:130–151`

A fresh instance receives hardware state without active jobs, arm times, counts, speed history or ribbon overrides. An active curse can disappear. The triggering input is discarded on trap.

**Fix:** Preserve authoritative jobs and counters outside WASM or introduce versioned snapshot/restore. Require successful recovery initialization and enforcement reconciliation before declaring the guest healthy.

### R6. OTA persistence failure still returns success — High

`box/src/wasm_host.rs:268–291` · `box/src/runner.rs:909–919` · `server/docs/BOX_WASM_ABI.md:140–151`

A failed disk commit is logged and the candidate becomes active in memory. The GM receives success even though reboot can revert the module. This contradicts the documented rollback contract.

**Fix:** Propagate disk failure before swapping, preserve a known-good module and roll back after repeated runtime failures.

### R7. Guest cleanup and recovery failures are suppressed — Medium–High

`box/src/wasm_host.rs:117–163,228–244` · `server/crates/box-logic/src/lib.rs:666–708`

The boxed-slice layout is consistent for valid inputs. The host bounds memory access and output length, but ignores deallocation and cleanup fuel errors. Write and oversized-output failures can exit before normal cleanup. Discarding failed instances mitigates some paths. Recovery initialization uses an empty action list on failure.

**Fix:** Mark cleanup failures as instance failures, surface initialization errors and bound repeated recovery attempts before fallback.

### R8. HTTP chunk arithmetic can overflow — High

`box/src/wasm_host.rs:455–480` · `box/Cargo.toml:19–23`

Parsed chunk sizes enter unchecked additions before bounds checks. Malformed lengths can yield invalid slicing, particularly on 32-bit ARM. Release panics abort the process. The parser also skips trailing chunk bytes without verifying CRLF.

**Fix:** Use checked arithmetic, validate remaining budget before slicing and reject invalid delimiters and incomplete framing.

### R9. Disk and CPU work can stall async processing — High under load

`box/src/main.rs:11` · `box/src/runner.rs:174–182,574–594,903–907` · `box/src/outbox.rs:75–100` · `box/src/audio_cache.rs:38–45,73–116` · `box/src/wasm_host.rs:268–291` · `server/src/api/auth.rs:42–43,102–110` · `server/src/server/audio.rs:58–61,82–100`

The box runs single-threaded Tokio. Full spool rewrites, WAV hashing, cache scans and OTA compilation can delay GPIO and watchdog processing. Draining a backlog rewrites approximately quadratic data volume. Server Argon2 and file reads also execute inline.

**Fix:** Use bounded blocking workers, move compilation outside the active-instance lock and replace repeated queue rewrites with journaling.

## 4. Comms queue and VoLTE

### Q1. Server timeout can expire during successful playback — High

`server/src/server/comms.rs:21–24,217–234` · `box/src/audio_cache.rs:12–16` · `box/src/runner.rs:751–766,778–829,844–858` · `ec21/ec21-proto/src/lib.rs:93–96`

Download, ringing and playback allow 30 + 30 + 120 = 180 seconds before dialing, cleanup and network overhead. The server waits 160 seconds. Premature failure can trigger fallback or the next call while playback continues.

**Fix:** Establish one end-to-end deadline with ACK margin and distinguish progress from terminal outcomes.

### Q2. Restart and ACK loss can duplicate delivery — High

`server/src/server/comms.rs:138–149,181–215,241–258` · `server/src/server/mqtt.rs:283–307` · `box/src/runner.rs:638–715`

Startup returns all sending items to pending. An already delivered message can be sent again if the server failed before recording success.

**Fix:** Persist a stable attempt identity before publish, retain box receipts across reconnects and distinguish uncertain delivery from confirmed failure.

### Q3. Failed calls can lose their fallback SMS — High

`server/src/server/comms.rs:289–313`

Failure marking and fallback insertion commit separately. A crash between them leaves a failed call without a fallback. Startup only recovers sending items.

**Fix:** Commit both changes together and enforce uniqueness of the fallback's parent relationship.

### Q4. Call events and cleanup need reconciliation — Medium–High

`box/src/runner.rs:175–177,197–199,766–858` · `ec21/ec21-proto/src/lib.rs:87–96` · `ec21/ec21-proto/src/types.rs:334–349`

The receiver is acquired before dial and immediate Active is handled. Lagged events are ignored, a closed stream exits without hangup, terminal dial states can wait unnecessarily, and fast disconnect can race playback. Hangup errors are ignored.

**Fix:** Reconcile uncertain state with call.list, handle immediate terminal states and centralize cleanup. Spawned SMS and playback waits alone should not starve HangGuard. Inline blocking and MQTT stalls are the greater risk.

### Q5. Queue claiming assumes one healthy worker — Medium

`server/src/server/comms.rs:138–166,181–200,241–258,273–285`

Selection and marking sending are separate operations with no pending-state condition on the update. Multiple workers could claim the same item. Failed completion writes can strand an item until restart. Linear backoff treats permanent and transient errors alike.

**Fix:** Claim with a conditional update returning the row, record a lease, reconcile expired leases and classify permanent failures.

## 5. Box logic, sensors and audio

### B1. SpeedLimit counts pre-curse movement — High

`server/crates/box-logic/src/lib.rs:347–389,507–527`

Global speed history is filtered by rolling window without the job's arm time. Earlier travel can penalize immediate compliance. Sparse samples, uneven cadence, backward jumps and windows exceeding five minutes also distort averages.

**Fix:** Bound observations to the armed interval, require adequate fresh coverage and weight by elapsed time where sampling cadence varies.

### B2. Clock corrections and delayed ticks affect enforcement — High

`server/crates/box-logic/src/lib.rs:227–266,274–389,507–527`

Tick processing arms before expiring jobs. A delayed tick can arm and expire a job together. Sensor handlers can count violations after expiry until the next tick. Wall-clock jumps affect warmup, holdoff and history retention.

**Fix:** Expire first, reject expired submissions, check effective time in sensor handlers and use monotonic timing for local intervals while retaining absolute event timestamps.

### B3. Manual guard changes bypass reconciliation — High

`server/crates/box-logic/src/lib.rs:457–471,532–587` · `box/src/runner.rs:249–267` · `ec21/ec21-proto/src/types.rs:653–695`

Ribbon and DontMove correctly share Move, while FragileBox uses Shock. Direct SetGuard actions can nevertheless change hardware without updating the reconciliation cache.

**Fix:** Include manual settings in reconciliation or reject conflicting overrides during enforcement. Track hardware confirmation.

### B4. Audio eviction and concurrent downloads can break calls — Medium–High

`box/src/audio_cache.rs:34–54,73–78,89–116` · `box/src/runner.rs:197–199,751–766`

Hits do not refresh modification time, so pruning follows file age rather than last use. Same-digest writers share a temporary file. Prefetch can evict a selected clip before playback, and existing files are read fully before size validation.

**Fix:** Coalesce digest downloads, track use, pin active clips and validate metadata before reading.

### B5. LED override and GNSS freshness can remain stale — Medium

`server/crates/box-logic/src/lib.rs:153–162,474,591–620`

Manual override disables ordinary LED reconciliation without an evident reset path. A first fix sets has_fix without a freshness timeout. The LED can obscure active enforcement or stale positioning.

**Fix:** Add override expiry or explicit reset, specify priority for enforcement and track last valid fix time.

## 6. Leptos SSR, hydration and SSE

### U1. First-visit spectator scoreboard can fail authorization — Medium–High, runtime verification needed

`server/src/api/spectator.rs:128–156,161–186` · `server/src/api/ledger.rs:109–125` · `server/src/ui/spectator.rs:81–97,151–164` · `server/src/ui/scoreboard.rs:93–96` · `server/src/server/cookies.rs:15–29`

Roster and telemetry receive the validated URL code. The scoreboard receives only game ID and reads the incoming cookie. Set-Cookie on an SSR response cannot update that request's cookie jar. A first visit can therefore hydrate an unauthorized scoreboard until refetch.

**Fix:** Pass the validated code through a spectator scoreboard entrypoint using the same authorization helper as the other panels.

### U2. Overlapping invalidations can cause redundant loads and flicker — Medium

`server/src/ui/events.rs:98–110` · `server/src/ui/player/mod.rs:43–64` · `server/src/ui/admin/mod.rs:169–188` · `server/src/ui/admin/game.rs:64–94` · `server/src/ui/scoreboard.rs:93–112,131–133` · `server/src/api/ledger.rs:370–374`

GameChanged increments both game and score ticks. Claims also emit ScoresChanged, and local action versions can trigger further loads. Broad parent Suspense refreshes may replace established views and reset forms. The scoreboard's client effect and single Transition do not establish a multiple-Suspense-boundary violation.

**Fix:** Coalesce invalidations, narrow resource dependencies, preserve stable children and use Transition where established content should remain visible.

### U3. ExceptTeam includes unassigned players — Medium

`server/src/server/events.rs:129–143,190–201` · `server/PLAN.md:46–51`

An absent team differs from the excluded team. SSE membership also omits confirmation status. Future Hunter-only pushes could reach unassigned or unconfirmed players.

**Fix:** Require confirmed membership in an eligible team and authorize sensitive fetches independently.

### U4. SSE authorization queries scale with subscribers and events — Medium

`server/src/server/events.rs:115–201,229–234`

Per-message database checks support revocation but can multiply SQLite work during frequent telemetry updates.

**Fix:** Measure pool pressure. If needed, share short-lived authorization context with explicit membership and revocation invalidation. Keep current authorization on sensitive resource loads.

## 7. Architecture and maintainability

### A1. Public metadata scope is broader than necessary — Low–Medium

`server/src/api/games.rs:91–107,459–474` · `server/src/api/teams.rs:92–106`

ID-based lookups expose historical game and team metadata, including Hunted identity and rules. Ordinary game projections correctly omit both bearer codes.

**Fix:** Document intended public fields, use a minimal projection and restrict historical lookups where appropriate.

### A2. Audio catalogue reads whole files without matching box limits — Medium

`server/src/server/audio.rs:58–75,82–100,109–114` · `box/src/audio_cache.rs:12–16`

Catalogue enumeration and clip resolution read complete files. The box imposes a four-MiB cap that the server catalogue does not enforce. A selectable clip may always fail on the box.

**Fix:** Index validated size, format, duration and digest. Cache unchanged metadata and avoid blocking async request processing.

### A3. Documented guarantees exceed current behavior — Medium

| Guarantee | Reference | Gap |
|---|---|---|
| Offline store-and-forward | `server/PLAN.md:56–63` | C5, local enqueue removes durable evidence |
| Frozen game timers | `server/PLAN.md:42–44` | R2, paused time consumes immunity |
| Leak-free ABI cleanup | `server/docs/BOX_WASM_ABI.md:78–93` | R7, cleanup errors ignored |
| Atomic OTA rollback | `server/docs/BOX_WASM_ABI.md:140–151` | R6, failed persistence accepted |
| Runtime recovery | `server/docs/BOX_WASM_ABI.md:130–135` | R5, active enforcement state lost |
| Sequential communications | `server/src/server/comms.rs:1–5` | R4 and Q1, timed-out commands can overlap |

Resolve these gaps before using automated events as authoritative penalty evidence.

## 8. Controls worth preserving

- Conditional single-use claim rotation and one-open-hold index — `server/src/api/ledger.rs:330–347`, `server/migrations/20261205111114_init.sql:66–67`.
- Separate player/admin mutations and admin-only comms — `server/src/api/teams.rs:167–217`, `server/src/api/comms.rs:9–72`.
- Secret-free ordinary game projections and invalidation-first SSE — `server/src/api/games.rs:91–107`, `server/src/server/events.rs:158–201`.
- WASM fuel, memory and output limits, checked memory access and lock release before asynchronous actions — `box/src/wasm_host.rs:59–112,117–163`, `box/src/runner.rs:235–242`.
- Unified guard thresholds and SHA-verified audio — `server/crates/box-logic/src/lib.rs:532–587`, `box/src/audio_cache.rs:19–54`.
- The inspected SQL predominantly uses bound parameters. No obvious SQL injection was identified. This was a static review, not exhaustive runtime verification.

## 9. Remediation order

1. **Before a competitive field test:** Fix C1–C5, remove sensitive logs and NFC summaries, and close verification races and SMS abuse paths.
2. **Before automated penalties or communications:** Resolve claim eligibility, lifecycle races, paused immunity, guest recovery, command ordering, queue deadlines, delivery ambiguity and HTTP framing. Establish the spectator location policy.
3. **Before scaling:** Test fresh spectator sessions, narrow UI invalidations, profile SSE and disk work, and validate sensor timing and audio eviction under load.

## 10. Regression plan

These tests are proposed. None were executed during the audit.

| Scenario | Required result |
|---|---|
| Successful and failed calls followed by GPIO, GNSS and SMS | All subscribed events continue |
| Anonymous player lookup | No private record returned |
| Concurrent number replacement and confirmation | Only the matching destination is verified |
| Concurrent resend and same-number changes | One issuance per cooldown |
| Two claims using the same code | Exactly one new hold |
| Deactivation, reassignment or pause racing a claim | No unauthorized hold or inconsistent state |
| Pause during immunity | Remaining playing time preserved |
| Failed EEPROM or guard write | Negative result, retry and confirmed reconciliation |
| Restart after local publish but before receipt | Event retained and processed once |
| MQTT saturation during backlog drain | Tick, GPIO and watchdog processing continue |
| OTA disk failure or repeated traps | Known-good module and active enforcement preserved |
| Malformed HTTP chunks | Controlled error without process termination |
| Uncached long call and lost call events | Reconciled outcome without premature fallback |
| Restart after delivery or during fallback insertion | No unnecessary duplicate or missing fallback |
| Fresh spectator URL without cookies | Authorized scoreboard, roster and telemetry |
| Spectator NFC event | No raw records or claim URI |
| Pre-curse movement, delayed ticks and clock corrections | Only eligible observations count |
| Concurrent prefetch and playback | Selected clip remains available |
