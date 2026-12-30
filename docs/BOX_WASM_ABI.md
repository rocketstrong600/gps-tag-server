# On-Box `wasmi` Runtime & Binary ABI (`box-logic`)

This document describes the architecture, binary ABI, safety boundaries, and OTA update lifecycle for running hot-swappable WebAssembly game logic (`box_logic.wasm`) on the EC21-AU + STM32 hardware game box (`gps-tag-box`).

---

## 1. Why This Architecture Exists

The hardware box runs Linux on a 32-bit ARMv7 Cortex-A7 (Quectel EC21-AU, ~128 MiB RAM) attached over UART to an STM32F412RG board. Two local daemons (`ec21d` and `ec21-boardd`) already expose a stable JSON-RPC/event abstraction over hardware (GNSS, cellular/SMS, GPIO Pin 3, BMI160 IMU motion/shock guards, piezo buzzer, RGB/status LED, ST25DV16K NFC tag, and watchdog).

Splitting the box software into a **native Rust host** (`gps-tag-box`) and a **sandboxed WebAssembly guest** (`box-logic`) gives us:

1. **Fast game-rule iteration without reflashing the box:** Tweaking curse warmups, IMU thresholds, rolling speed-limit windows, LED priorities, or Pin 3 debounce only requires rebuilding a ~51 KiB `.wasm` file and pressing **Update Box software** on the Gamemaster's Boxes page.
2. **Offline autonomy in LTE dead zones:** The guest runs 1 Hz ticks and processes IMU/GNSS/GPIO events directly on the box, arming/disarming STM32 guards on schedule and emitting timestamped events into the host's `/data/` store-and-forward outbox.
3. **Zero native FFI sprawl:** Instead of exposing 30 individual C host functions (`set_led`, `arm_guard`, `play_sound`, ...), the guest is a **pure state machine** with **zero host imports** and **4 tiny C ABI exports**, communicating via typed `postcard`-serialized Rust enums shared with the server through `crates/box-proto`.
4. **Unbrickable OTA & recovery:** Infrastructure commands (`Ping`, `SendSms`, `UpdateWasm`) stay in the native host. Even if a pushed `.wasm` module traps, runs out of fuel, or exceeds its memory cap, MQTT stays up and the Gamemaster can push a fix immediately.

---

## 2. System Topology

```mermaid
flowchart LR
    subgraph Server["gps-tag-server (x86_64)"]
        UI["AdminBoxPanel UI"]
        OTA["GET /api/box/logic.wasm\n+ SHA-256"]
        MQTT_S["Embedded rumqttd (:1883)"]
    end

    subgraph Box["EC21-AU Hardware Box (armv7-musleabihf)"]
        subgraph Host["gps-tag-box (native Rust host)"]
            MQTT_C["rumqttc client"]
            OUTBOX["/data/gps-tag-box/\noutbox.jsonl + logic.wasm"]
            HTTP["Pure-Rust HTTP/1.1\nOTA Downloader"]
            WASMI["wasmi 2.0.6 Engine\n(fuel + 4 MiB mem cap)"]
        end
        subgraph Guest["box_logic.wasm (wasm32)"]
            SM["BoxLogic State Machine\n(Pin 3, Curses, Guards, LED)"]
        end
        DAEMONS["ec21d + ec21-boardd\n(GNSS, GPIO 42, STM32 IMU/NFC/Buzzer)"]
    end

    UI -->|UpdateWasm cmd| MQTT_S
    MQTT_S <-->|MQTT QoS 0/1 JSON| MQTT_C
    HTTP -->|HTTP GET .wasm| OTA
    HTTP -->|SHA-256 verify + smoke test| WASMI
    WASMI <-->|4 C exports + postcard bytes| SM
    Host <-->|Unix socket JSON-RPC| DAEMONS
    Host <--> OUTBOX
```

### Crate & Repo Layout

| Component | Location | Target | Role |
| :--- | :--- | :--- | :--- |
| `box-proto` | `gps-tag-server/crates/box-proto` | `x86_64`, `armv7`, `wasm32` | Shared MQTT DTOs + `wasm_abi::{WASM_ABI_VERSION, GuestInput, HostAction}` |
| `box-logic` | `gps-tag-server/crates/box-logic` | `wasm32-unknown-unknown` | Pure Rust game-logic guest compiled to `box_logic.wasm` (~51 KiB) |
| `gps-tag-server` | `gps-tag-server/src/server/box_ota.rs` | `x86_64` (`ssr`) | Serves `/api/box/logic.wasm` + `/api/box/logic.sha256` on demand from disk |
| `gps-tag-box` | `../gps-tag-box/src/wasm_host.rs` | `armv7-unknown-linux-musleabihf` | Embeds `wasmi 2.0.6`, loads/persists `logic.wasm`, runs OTA hot-swap |

---

## 3. Binary ABI Contract (`WASM_ABI_VERSION = 1`)

The guest module has **zero host imports** (pure computation) and exports linear memory plus exactly **4 C ABI functions**:

```rust
// Exported by crates/box-logic (cdylib)
pub extern "C" fn abi_version() -> u32;
pub extern "C" fn alloc(len: u32) -> u32;
pub extern "C" fn dealloc(ptr: u32, len: u32);
pub extern "C" fn handle(ptr: u32, len: u32) -> u64;
```

> **Why `dealloc` instead of `free`?**
> Exporting `#[no_mangle] pub extern "C" fn free(ptr: u32, len: u32)` collides with libc's `free(*mut c_void)` when running native `cargo test` on the guest crate (`deny(invalid_runtime_symbol_definitions)`). Naming the pair `alloc` / `dealloc` allows native unit tests and `wasm32-unknown-unknown` builds to share the exact same crate cleanly.

### Call & Memory Lifecycle

Every host → guest invocation follows a strict, leak-free protocol:

1. **Encode:** Host serializes a `GuestInput` enum with `postcard::to_stdvec`.
2. **Fuel:** Host resets the store's fuel budget (`HANDLE_FUEL = 5_000_000`).
3. **Allocate & Write Input:** Host calls `in_ptr = alloc(in_len)` and copies `in_bytes` into linear memory via `Memory::write`.
4. **Execute:** Host calls `packed = handle(in_ptr, in_len)`.
5. **Reclaim Input:** Host grants `DEALLOC_FUEL = 500_000` and calls `dealloc(in_ptr, in_len)` — even if `handle` returned `0`.
6. **Unpack Output:**
   - `packed == 0` signals a guest decode/encode error.
   - Otherwise `out_ptr = (packed >> 32) as u32` and `out_len = (packed & 0xFFFF_FFFF) as u32`.
   - Host checks `out_len <= MAX_OUTPUT_BYTES` (1 MiB).
7. **Read & Reclaim Output:** Host copies `out_len` bytes via `Memory::read`, then calls `dealloc(out_ptr, out_len)`.
8. **Decode & Execute:** Host deserializes `Vec<HostAction>` via `postcard::from_bytes` and executes each action asynchronously against `ec21d`, `ec21-boardd`, `EventOutbox`, and `MqttHandle` (never holding the `WasmHost` mutex across `.await`).

### Serialization Notes (`postcard` vs. MQTT JSON)

`postcard` is a compact, non-self-describing binary format. Because non-self-describing formats cannot deserialize internally tagged enums (`#[serde(tag = "...")]`), all shared enums in `crates/box-proto` (`BoxOnlineStatus`, `BoxLedMode`, `BoxCurseKind`, `BoxEvent`, `BoxCommand`, `GuestInput`, `HostAction`) use serde's default **externally tagged** representation with `#[serde(rename_all = "snake_case")]`.

This lets the exact same Rust types serialize cleanly to:
- **JSON** over MQTT (`gps-tag-server` ↔ `gps-tag-box`) and Leptos server functions, and
- **`postcard` binary** across the `wasmi` linear memory boundary (`gps-tag-box` ↔ `box_logic.wasm`).

---

## 4. Host vs. Guest Responsibility Split

### Always Native Host (`gps-tag-box`)
- Daemon sockets (`ec21d`, `ec21-boardd`), reconnects, and `HangGuard` (60 s anti-freeze thread).
- STM32 hardware watchdog arming/disarming and clean shutdown disarming.
- MQTT transport (`rumqttc`), LWT, and `/data/gps-tag-box/outbox.jsonl` persistence.
- **Infrastructure commands** (cannot be bricked by a faulty guest):
  - `BoxCommand::Ping`
  - `BoxCommand::SendSms`
  - `BoxCommand::UpdateWasm`
- **Turning off:** `PowerOff` goes to `box-logic`, which plays `RTTTL_POWER_OFF` and returns `HostAction::PowerOff`. If it doesn't, because it's an older module or it trapped, the host turns the Box off anyway. The host runs `/sbin/poweroff`: Linux shuts down, then the STM32 cuts the power, two minutes later at most. From then on a phone **writing** the NFC tag turns the Box back on. Reading the tag doesn't. The server writes the claim link again once the Box is back.

### Delegated to WASM Guest (`box-logic`)
- **Inputs (`GuestInput`):** `Init`, 1 Hz `Tick`, `GnssFix`, `ImuMoved`, `ImuShock`, `Pin3Changed`, `NfcWritten`, `LinkState`, and game/hardware `Command`s (`StartCurse`, `CancelCurse`, `SyncCurses`, `SetRibbonLock`, `SetClaimNfc`, `SetGnss`, `SetGuard`, `SetLed`, `PlaySound`, `PlayRtttl`, `BuzzerStop`, `SetVolume`, `PowerOff`).
- **Outputs (`Vec<HostAction>`):** `SetGuard`, `SetLed`, `PlaySound`, `PlayRtttl`, `BuzzerStop`, `SetVolume`, `SetClaimNfc`, `SetGnss`, `EmitEvent`, `SendAck`, `SetActiveCurses`, `Log`, `PowerOff`.
- **Unified Guard Reconciliation:** Pin 3 pull-ribbon lock and active `DontMove` curses share the single STM32 `Move` guard; `FragileBox` curses drive the `Shock` guard. `box-logic` reconciles the tightest active thresholds across all active sources and only emits a `SetGuard` action when the desired config changes — so reinserting Pin 3 during a `DontMove` curse will **not** prematurely disarm the curse.
- **Settling the pose:** The `Move` guard measures from the pose the Box was in the moment it was armed, so a pose taken while the Box is carried reads as movement for good once it's put down. `box-logic` treats every new pose as unsettled: on each `Tick` after the guard has tripped it disarms and arms again, and once the Box has gone 2 s without tripping it takes the pose one last time and leaves it. Until then the ribbon alarm still sounds, but `RibbonViolation` and `CurseViolation` are held back until the Box has gone 5 s without lying still, so carrying on through the start still counts. After any movement the pose settles again, wherever the Box ends up.
- **Movement alarm:** The ribbon lock and `DontMove` sound `RTTTL_MOVED`, a tune in `box-logic`, not the board's `error` sound: that one is 330 and 262 Hz, and the piezo is only loud from about 2.5 to 6 kHz.
- **Autonomous Offline Curses:**
  - `FragileBox` — warmup countdown → arms STM32 `Shock` guard → logs `CurseViolation` on shock → auto-disarms & emits `CurseFinished` at `expires_at_unix`.
  - `DontMove` — warmup countdown → arms STM32 `Move` guard and settles its pose → logs `CurseViolation` on movement → auto-disarms & emits `CurseFinished` at `expires_at_unix`.
  - `SpeedLimit` — tracks a rolling time window of GNSS `speed_mps` fixes (requires ≥ 2 samples to avoid single-fix GPS spikes, with a 5 s violation cooldown) → emits `CurseViolation` / `CurseFinished`.
- **Countdown:** While a curse warms up, `box-logic` beeps on the tick: every 5 s, every second for the last 10 s (`RTTTL_COUNTDOWN`), a higher double beep for the last 3 s (`RTTTL_COUNTDOWN_LAST`), then `RTTTL_CURSE_ARMED` when the guard arms. It keeps quiet for 2 s after any other sound, since a new sound cuts off the one playing.
- **Curse over:** `RTTTL_CURSE_CLEAR`, a quick run up the scale, plays when the last curse on the Box runs out or is called off. While another is still on, it's the board's `ok` instead, so nobody takes it to mean they can move. A curse called off within 10 s of being broken, or within 2 s of another sound (a claim's `success`), ends without a sound, and so does one that a pause takes off the Box (`SyncCurses`).
- **Volume:** `Init` sets the buzzer to 100% (`VOLUME_PERCENT`), so its level is known: the board can't report it. That covers a start, an OTA swap and trap recovery, and `ec21-boardd` sends it again if the STM32 restarts. A `SetVolume` command lasts until the next `Init`.
- **LED Priority:** Pin 3 pulled (fast blink) > active curse (medium blink) > offline/STM32 down (slow blink) > online idle (solid on), with manual `SetLed` override support.

---

## 5. Sandboxing, Fallback & OTA Hot-Swap Safety

### `wasmi 2.0.6` Sandbox Limits
- Built with `default-features = false, features = ["stable", "std", "validate", "auto-dispatch"]` (retains full WebAssembly binary validation and fast dispatch while omitting the `wat` text parser and `memory64` for a smaller static `armv7` binary).
- **Fuel metering** (`Config::consume_fuel(true)`): `INIT_FUEL = 10M`, `HANDLE_FUEL = 5M`, `DEALLOC_FUEL = 500k`. An infinite loop traps cleanly instead of freezing the box.
- **Memory & table limits** (`StoreLimitsBuilder`): capped at **4 MiB** linear memory, 1 instance, 2 tables.
- **Automatic trap recovery:** If `handle()` ever traps at runtime, `WasmHost` logs the error, re-instantiates a fresh instance from the active module bytes, and sends a recovery `GuestInput::Init` with current hardware state.

### Built-In Fallback & Disk Persistence
- `gps-tag-box` embeds a vendored release `box_logic.wasm` (`assets/box_logic.wasm`, refreshed by its `scripts/update-logic-wasm.sh`) via `include_bytes!`.
- On boot, `WasmHost::open("/data/gps-tag-box")` tries `/data/gps-tag-box/logic.wasm` first; if missing or corrupt, it seamlessly falls back to the embedded module.

### Atomic OTA Update Sequence
1. Gamemaster presses **Update Box software** in `/admin` (or calls `admin_update_box_wasm`).
2. `gps-tag-server` reads `Config.toml`'s `box_wasm_path` from disk on demand, computes its SHA-256, and publishes `BoxCommand::UpdateWasm { url: "<public_base_url>/api/box/logic.wasm", sha256 }` over MQTT (30 s ack timeout).
3. `gps-tag-box` downloads the bytes via its pure-Rust HTTP/1.1 client (`tokio::net::TcpStream`, 2 MiB max cap, 20 s timeout — zero TLS/C cross-compile dependencies).
4. **Verify before swap:**
   1. Verify `sha256(downloaded) == expected_sha256`.
   2. Compile and instantiate in `wasmi` and verify `abi_version() == WASM_ABI_VERSION`.
   3. Smoke-test the candidate instance by running `GuestInput::Init`.
   4. Atomically persist via `/data/gps-tag-box/logic.wasm.tmp` → `rename` → `/data/gps-tag-box/logic.wasm`.
   5. Hot-swap the active instance, execute the returned `Init` actions, republish `BoxOnlineStatus::Online { wasm_sha256: Some(...) }`, and reply with `CommandAck { ok: true }`.
5. If **any** step fails, the previous module stays active untouched and `CommandAck { ok: false, message }` reports the exact failure to the Gamemaster UI.

---

## 6. Developer Workflow: Updating Box Logic

```bash
# 1. Edit game logic in crates/box-logic/src/lib.rs and run native unit tests
cargo test --manifest-path crates/box-logic/Cargo.toml

# 2. Compile the optimized release WASM bundle (~51 KiB)
cargo build --manifest-path crates/box-logic/Cargo.toml \
  --release --target wasm32-unknown-unknown

# 3. Verify the real .wasm inside wasmi 2.0.6 via gps-tag-box host tests
#    (vendors the build into the Box and tests against your local box-proto)
(cd ../gps-tag-box && scripts/update-logic-wasm.sh \
  && cargo --config .cargo/local-deps.toml test)

# 4. Push live to the box!
#    gps-tag-server reads box_logic.wasm from disk on demand — no server restart
#    needed. Open /admin and press "Update Box software" on the Box's card.
```

> **When DO you need to rebuild `gps-tag-box` itself?**
> Only when changing `WASM_ABI_VERSION`, adding new `GuestInput` / `HostAction` variants, or modifying native host drivers (`ec21d`, `ec21-boardd`, MQTT, or outbox). Pure logic changes inside `box-logic` are 100% OTA. Refreshing the Box's vendored fallback module is optional and only changes what a freshly flashed, offline box boots with.
