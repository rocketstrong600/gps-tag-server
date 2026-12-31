"""Run a phone test game behind the HTTPS dev site. It builds nothing.

    LEPTOS_HASH_FILES=true cargo leptos build --release --precompress
    python3 end2end/phone_test.py                # start, seeding a game on the first run
    python3 end2end/phone_test.py --reset        # throw the game away and seed a new one

    LEPTOS_HASH_FILES=true cargo leptos build    # or a debug build, for a debug-only bug
    python3 end2end/phone_test.py --debug        # same game; rebuild release afterwards

Hashed file names stop a phone from pairing a new page with an old cached client.

The server listens on 127.0.0.1:3000 (and MQTT on 127.0.0.1:1883), where nginx
publishes https://widegame.alcorlabs.com, so stop `cargo leptos watch` first.
The game lives in target/phone-test/ and survives restarts, so phones stay
signed in when you rebuild and start again. Ctrl-C stops the server.

The GM password and the Decision Model settings come from this checkout's
Config.toml (or --config), and are never printed. Without one, a password is
made up for the test and printed. --no-ai leaves the Decision Model key out,
so AI-reviewed evidence goes to the Gamemaster's queue.
"""

import argparse
import contextlib
import http.cookiejar
import json
import os
from pathlib import Path
import random
import secrets
import shutil
import signal
import socket
import sqlite3
import subprocess
import sys
import time
import tomllib

from live_game import ROOT, SITE, Session, client_routes, site_file, site_hashes

STATE = ROOT / "target/phone-test"
# Where nginx sends the HTTPS site and MQTTS. --http-port and --mqtt-port move them,
# to try the script beside the dev server.
ADDR = ["127.0.0.1", 3000]
MQTT = ["127.0.0.1", 1883]
PIN = "1234"

# Cairns has no GPS challenge yet. Any fresh fix passes this one, wherever the phone is.
CHECK_IN = """
[[cards]]
id = "phone-check-in"
kind = "challenge"
category = "Tourist"
template = "challenge_tourist"
title = "Check In"
body = "Send your team's location."

[cards.economy]
reward_cash = 20
reward_time_secs = 0

[cards.verify]
capture = "gps"
reviewer = "auto_gps"
"""

# One of each kind of evidence the camera sheet handles, for the showcase team.
SHOWCASE = [
    "pictionary",      # photo with a typed label, judged by the Decision Model
    "traffic",         # video clip with sound
    "example-riddle",  # typed answer for the Gamemaster
    "phone-check-in",  # location
    "rainbows",        # six photo checkpoints
    "paparazzi",       # a curse to hold
    "dowsing",         # a power-up to hold
]
TEAMS = {"Red": ["Red", "Red 2"], "Blue": ["Blue"], "Green": ["Green"]}


def find_binary(profile):
    for path in (ROOT / f"target/{profile}/gps-tag-server", ROOT / f"target/server/{profile}/gps-tag-server"):
        if path.exists():
            return path
    sys.exit(f"No {profile} server binary. Run: " + build_command(profile))


def build_command(profile):
    return "LEPTOS_HASH_FILES=true cargo leptos build" + (" --release --precompress" if profile == "release" else "")


def check_site(binary, profile):
    # Every build writes target/site, so it holds whichever was built last.
    try:
        hashes = site_hashes(binary)
    except FileNotFoundError:
        hashes = None
    if hashes is None:
        sys.exit("target/site holds a build without hashed file names. Run: " + build_command(profile))
    wasm = site_file(binary, "wasm")
    if not wasm.exists():
        sys.exit(f"target/site doesn't hold the {profile} build. Run: " + build_command(profile))
    if profile == "debug":
        return
    if not wasm.with_name(wasm.name + ".br").exists():
        sys.exit("The release build isn't compressed. Run: " + build_command(profile))


def check_ports_free():
    for host, port in (ADDR, MQTT):
        with contextlib.suppress(OSError), socket.create_connection((host, port), timeout=0.5):
            sys.exit(f"{host}:{port} is in use. Stop `cargo leptos watch` (or the other server) first.")


def source_config(path):
    if path is None:
        path = ROOT / "Config.toml"
    if not path.exists():
        return {}
    with path.open("rb") as f:
        return tomllib.load(f)


def toml_value(value):
    return json.dumps(value) if isinstance(value, str) else str(value).lower()


def write_config(source, public_url, use_ai, packs_dir):
    password = source.get("admin_password")
    made_up = password is None
    if made_up:
        password = secrets.token_urlsafe(9)
    config = {
        "dev_mode": True,
        "admin_password": password,
        "db_path": "game.db",
        "mqtt_bind": f"{MQTT[0]}:{MQTT[1]}",
        "public_base_url": public_url,
        "box_base_url": public_url,
        "secure_cookies": True,
        # Nothing reaches a phone by SMS without a Box, so new sign-ups need these.
        "dev_log_conf_codes": True,
        "packs_dir": str(packs_dir),
        "uploads_dir": str(STATE / "uploads"),
        "audio_dir": str(ROOT / "audio"),
        "box_wasm_path": str(ROOT / "crates/box-logic/target/wasm32-unknown-unknown/release/box_logic.wasm"),
    }
    for key in ("time_zone", "decision_model", "decision_api_base", "google_places_key"):
        if key in source:
            config[key] = source[key]
    if use_ai and source.get("decision_api_key"):
        config["decision_api_key"] = source["decision_api_key"]
    path = STATE / "Config.toml"
    path.touch(mode=0o600)
    path.write_text("".join(f"{key} = {toml_value(value)}\n" for key, value in config.items()))
    return password, made_up, "decision_api_key" in config


GAME_STATE_ENTRIES = ("game.db", "game.db-wal", "game.db-shm", "uploads", "seed.json", "Config.toml")


def clear_game_state(keep_packs):
    if not STATE.exists():
        return
    names = list(GAME_STATE_ENTRIES)
    if not keep_packs:
        names.append("packs")
    for name in names:
        entry = STATE / name
        if not entry.exists() and not entry.is_symlink():
            continue
        if entry.is_dir() and not entry.is_symlink():
            shutil.rmtree(entry, ignore_errors=True)
        else:
            entry.unlink(missing_ok=True)


def check_packs_dir_safe(packs_dir):
    for name in GAME_STATE_ENTRIES:
        disposable = (STATE / name).resolve()
        if packs_dir == disposable or packs_dir.is_relative_to(disposable) or disposable.is_relative_to(packs_dir):
            sys.exit(f"Card packs directory ({packs_dir}) cannot overlap game state ({disposable})")


def has_card_id(path, card_id):
    try:
        doc = tomllib.loads(path.read_text())
    except (OSError, tomllib.TOMLDecodeError):
        return False
    return any(isinstance(c, dict) and c.get("id") == card_id for c in doc.get("cards", []))


def ensure_packs(packs_dir, seed_check_in):
    repo_packs = (ROOT / "packs").resolve()
    packs_dir.mkdir(parents=True, exist_ok=True)
    if not any(packs_dir.iterdir()):
        for pack in ("starter-pack", "cairns-city"):
            shutil.copytree(repo_packs / pack, packs_dir / pack)
    if not seed_check_in:
        return
    cairns = (packs_dir / "cairns-city").resolve()
    if not cairns.is_dir() or cairns.is_relative_to(repo_packs):
        return
    card_files = []
    main_cards = cairns / "cards.toml"
    if main_cards.is_file():
        card_files.append(main_cards)
    cards_dir = cairns / "cards"
    if cards_dir.is_dir():
        card_files.extend(sorted(cards_dir.glob("*.toml")))
    if any(has_card_id(f, "phone-check-in") for f in card_files):
        return
    # Always drop the showcase GPS card into its own file under `cards/` so we
    # never corrupt an existing `cards.toml` (e.g. one with `cards = []`).
    if cards_dir.exists() and not cards_dir.is_dir():
        return
    cards_dir.mkdir(exist_ok=True)
    if cards_dir.resolve().is_relative_to(repo_packs):
        return
    candidate = cards_dir / "phone-check-in.toml"
    suffix = 1
    while candidate.exists() or candidate.is_symlink():
        candidate = cards_dir / f"phone-check-in-{suffix}.toml"
        suffix += 1
    target = candidate.resolve()
    if not target.is_relative_to(repo_packs):
        target.write_text(CHECK_IN.lstrip())


def start_server(binary):
    env = dict(os.environ, LEPTOS_SITE_ADDR=f"{ADDR[0]}:{ADDR[1]}", LEPTOS_SITE_ROOT=str(SITE),
               LEPTOS_OUTPUT_NAME="gps-tag-server", LEPTOS_SITE_PKG_DIR="pkg", LEPTOS_ENV="PROD",
               LEPTOS_HASH_FILES="true")
    proc = subprocess.Popen([binary], cwd=STATE, env=env)
    for _ in range(150):
        if proc.poll() is not None:
            sys.exit("The server exited during startup")
        with contextlib.suppress(OSError), socket.create_connection(tuple(ADDR), timeout=1):
            return proc
        time.sleep(0.1)
    proc.terminate()
    sys.exit("The server did not start")


def local_session(routes):
    # The server sets Secure cookies (the phones use HTTPS), but seeding talks
    # to it directly over loopback HTTP.
    session = Session(f"http://{ADDR[0]}:{ADDR[1]}", routes)
    session.cookies.set_policy(http.cookiejar.DefaultCookiePolicy(secure_protocols=("https", "wss", "http")))
    return session


def seed(binary, password):
    routes = client_routes(binary)
    gm = local_session(routes)
    gm.call("admin_login", password=password)
    game = gm.call("create_game", game_name="Phone test", team_alloc_rule="user", starting_cash=500)["id"]
    gm.call("set_active_game", game_id=game)
    gm.call("admin_toggle_game_pack", game_id=game, pack_id="cairns-city", enabled="true")
    gm.call("admin_toggle_game_pack", game_id=game, pack_id="starter-pack", enabled="false")

    teams = {}
    number = 0
    for team, players in TEAMS.items():
        for name in players:
            number += 1
            player = local_session(routes).invited(gm, game)
            pid = player.call("create_player", game_id=game, player_name=name,
                              phone_contact=f"04000000{number:02}", pin=PIN)["id"]
            gm.call("admin_verify_player", player_id=pid)
            if team in teams:
                player.call("select_team", team_id=teams[team])
            else:
                teams[team] = player.call("create_team", team_name=team)["id"]

    # Hands are granted below rather than dealt, so the showcase team gets one
    # card of each kind instead of a random deal.
    with contextlib.closing(sqlite3.connect(STATE / "game.db")) as db, db:
        db.execute("UPDATE game_card_types SET starting = 0 WHERE kind = 'challenge' AND game_id = ?", (game,))
    hunted = gm.call("admin_start_game", game_id=game)["hunted_team_id"]
    showcase = next(name for name in TEAMS if teams[name] != hunted)

    catalog = gm.call("admin_list_game_cards", game_id=game)
    by_key = {row["card"]["id"]: row["game_card_id"] for row in catalog}

    def grant(team, key):
        try:
            gm.call("admin_grant_card", game_id=game, team_id=teams[team], game_card_id=by_key[key])
        except (AssertionError, KeyError) as exc:
            print(f"Couldn't give {team} '{key}': {exc}")

    for key in SHOWCASE:
        grant(showcase, key)
    challenges = [row["card"]["id"] for row in catalog
                  if row["card"]["kind"] == "challenge" and row["card"]["id"] not in SHOWCASE]
    for team in TEAMS:
        if team != showcase:
            for key in random.sample(challenges, 3):
                challenges.remove(key)
                grant(team, key)

    admin = gm.call("get_admin_game", id=game)["Authorized"]
    summary = dict(game=game, showcase=showcase,
                   hunted=next(name for name, tid in teams.items() if tid == hunted),
                   spectator_code=admin["spectator_code"])
    (STATE / "seed.json").write_text(json.dumps(summary, indent=2))
    return summary


def stop_on_signal(signum, frame):
    raise KeyboardInterrupt


def main():
    # Stop the server however the script is stopped: Ctrl-C (even when started as a
    # background job, which ignores it), `kill`, or a closed terminal.
    signal.signal(signal.SIGINT, stop_on_signal)
    signal.signal(signal.SIGTERM, stop_on_signal)
    signal.signal(signal.SIGHUP, stop_on_signal)
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--reset", action="store_true", help="throw the game away and seed a new one (keeps card packs)")
    parser.add_argument("--reset-packs", action="store_true",
                        help="replace card packs from the repo on a reset (discards Card Studio edits)")
    parser.add_argument("--config", type=Path, help="Config.toml to take the GM password and AI settings from")
    parser.add_argument("--packs-dir", type=Path,
                        help="persistent card packs directory (defaults to Config.toml's packs_dir or target/phone-test/packs)")
    parser.add_argument("--no-ai", action="store_true", help="leave the Decision Model key out")
    parser.add_argument("--public-url", default="https://widegame.alcorlabs.com")
    parser.add_argument("--http-port", type=int, default=ADDR[1])
    parser.add_argument("--mqtt-port", type=int, default=MQTT[1])
    parser.add_argument("--debug", action="store_true",
                        help="serve a debug build (`cargo leptos build`), slow to load but with debug checks")
    args = parser.parse_args()
    ADDR[1], MQTT[1] = args.http_port, args.mqtt_port

    profile = "debug" if args.debug else "release"
    binary = find_binary(profile)
    check_site(binary, profile)
    check_ports_free()
    source = source_config(args.config)
    if args.packs_dir:
        packs_dir = args.packs_dir.expanduser().resolve()
    elif source.get("packs_dir"):
        cfg_dir = (args.config.parent if args.config else ROOT).resolve()
        packs_dir = (cfg_dir / Path(source["packs_dir"]).expanduser()).resolve()
    else:
        packs_dir = (STATE / "packs").resolve()
    managed_packs = (STATE / "packs").resolve()
    check_packs_dir_safe(packs_dir)
    if args.reset_packs and packs_dir != managed_packs:
        sys.exit(f"--reset-packs only applies to the script-managed packs copy ({managed_packs}), not {packs_dir}")
    if args.reset:
        clear_game_state(keep_packs=not args.reset_packs)
    # seed.json is written last, so a run that stopped part-way seeds again from scratch.
    fresh = not (STATE / "seed.json").exists()
    if fresh:
        clear_game_state(keep_packs=True)
        STATE.mkdir(parents=True, exist_ok=True)
    ensure_packs(packs_dir, seed_check_in=fresh)
    password, made_up, ai = write_config(source, args.public_url, not args.no_ai, packs_dir)

    proc = start_server(binary)
    try:
        summary = seed(binary, password) if fresh else json.loads((STATE / "seed.json").read_text())
        url = args.public_url
        print(f"\nPhone test game {'seeded' if fresh else 'running'} at {url}")
        print(f"  Players sign in with their name and PIN {PIN}:")
        for team, players in TEAMS.items():
            role = " (dealt the showcase hand)" if team == summary["showcase"] else ""
            print(f"    {team}: {', '.join(players)}{role}")
        print(f"  {summary['hunted']} held The Box at the start.")
        print(f"  Gamemaster: {url}/admin with "
              + (f"the test password {password}" if made_up else "the password from your Config.toml"))
        print(f"  Spectators: {url}/spectate/{summary['spectator_code']}")
        print(f"  Card packs: {packs_dir}")
        print(f"  Decision Model: {'on' if ai else 'off, AI-reviewed evidence goes to the Gamemaster'}")
        print("Ctrl-C stops the server.\n", flush=True)
        proc.wait()
    except KeyboardInterrupt:
        pass
    finally:
        if proc.poll() is None:
            proc.terminate()
            proc.wait(timeout=10)


if __name__ == "__main__":
    main()
