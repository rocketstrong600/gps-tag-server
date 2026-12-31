"""Run after cargo leptos build with python3 end2end/live_game.py.

Use real HTTP, cookies, SSE and a throwaway local server. No device or SIM required.
"""

from concurrent.futures import ThreadPoolExecutor
import contextlib
import http.cookiejar
import json
import os
from pathlib import Path
import re
import secrets
import shutil
import socket
import sqlite3
import subprocess
import tempfile
import time
from urllib import error, parse, request

ROOT = Path(__file__).resolve().parents[1]
SITE = ROOT / "target/site"
BINARY = ROOT / "target/debug/gps-tag-server"


def free_port():
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


class TestServer:
    """A throwaway server in its own folder. `extra_config` is added to its
    Config.toml. It can be stopped and started again on the same address and
    database, to test what survives a restart."""

    def __init__(self, extra_config=""):
        self._folder = tempfile.TemporaryDirectory(prefix="gps-tag-test-")
        self.work = Path(self._folder.name)
        self.http_port = free_port()
        mqtt_port = free_port()
        while mqtt_port == self.http_port:
            mqtt_port = free_port()
        self.addr = f"127.0.0.1:{self.http_port}"
        self.url = f"http://{self.addr}"
        self.password = secrets.token_hex(16)
        self.db = self.work / "game.db"
        (self.work / "Config.toml").write_text(
            f'dev_mode = true\nadmin_password = "{self.password}"\n'
            f'mqtt_bind = "127.0.0.1:{mqtt_port}"\n'
            f'public_base_url = "{self.url}"\ndev_log_conf_codes = false\n' + extra_config
        )
        shutil.copytree(ROOT / "packs/starter-pack", self.work / "packs/starter-pack")
        self.proc = None

    def start(self):
        env = dict(os.environ, LEPTOS_SITE_ADDR=self.addr, LEPTOS_SITE_ROOT=str(SITE),
                   LEPTOS_OUTPUT_NAME="gps-tag-server", LEPTOS_SITE_PKG_DIR="pkg",
                   LEPTOS_HASH_FILES=str(site_hashes() is not None).lower())
        self.proc = subprocess.Popen([BINARY], cwd=self.work, env=env)
        for _ in range(100):
            if self.proc.poll() is not None:
                raise RuntimeError("Test server exited during startup")
            try:
                with socket.create_connection(("127.0.0.1", self.http_port), timeout=1):
                    return
            except OSError:
                time.sleep(0.1)
        self.stop()
        raise TimeoutError("Test server did not start")

    def stop(self):
        if self.proc is not None:
            self.proc.terminate()
            self.proc.wait(timeout=10)
            self.proc = None

    def __enter__(self):
        self.start()
        return self

    def __exit__(self, *exc):
        try:
            self.stop()
        finally:
            self._folder.cleanup()


@contextlib.contextmanager
def server():
    with TestServer() as test:
        yield test.url, test.password, test.db


class Session:
    def __init__(self, base, routes):
        self.base = base
        self.routes = routes
        self.cookies = http.cookiejar.CookieJar()
        self.client = request.build_opener(
            request.ProxyHandler({}), request.HTTPCookieProcessor(self.cookies)
        )

    def get(self, path):
        with self.client.open(self.base + path, timeout=12) as response:
            return response.read().decode()

    def invited(self, gm, game):
        """This session once it has opened the game's invite link, as a new player must."""
        self.get("/join/" + gm.call("get_admin_game", id=game)["Authorized"]["invite_code"])
        return self

    def call(self, action, *, reject=None, as_json=False, **fields):
        """`as_json` is for the functions that take their input as JSON."""
        headers = {"Accept": "application/json"}
        if as_json:
            data = json.dumps(fields).encode()
            headers["Content-Type"] = "application/json"
        else:
            data = parse.urlencode(fields).encode()
        req = request.Request(self.base + self.routes[action], data, headers)
        try:
            with self.client.open(req, timeout=12) as response:
                body = response.read()
        except error.HTTPError as exc:
            message = exc.read().decode()
            if reject and reject in message:
                return
            raise AssertionError(f"{action} returned {exc.code}: {message[:350]}") from exc
        assert reject is None, f"{action} should have rejected {reject}"
        return json.loads(body)


def card_step(instance, step="default"):
    """What proof of a card's step is for, as `open_capture` takes it."""
    return {"asked_by": "card", "id": instance, "step": step}


def site_hashes(binary=BINARY):
    # A build with LEPTOS_HASH_FILES=true puts a hash in each client file's name and
    # lists them in hash.txt beside the server binary. Each build empties pkg/, so an
    # unhashed WASM there means the last build (such as `cargo leptos watch`) didn't
    # hash, and any hash.txt is left over.
    if (SITE / "pkg/gps-tag-server.wasm").exists():
        return None
    lines = (Path(binary).parent / "hash.txt").read_text().splitlines()
    return dict((part.strip() for part in line.split(":", 1)) for line in lines if line.strip())


def site_file(binary, kind):
    hashes = site_hashes(binary)
    return SITE / (f"pkg/gps-tag-server.{hashes[kind]}.{kind}" if hashes else f"pkg/gps-tag-server.{kind}")


def client_routes(binary=BINARY):
    # Leptos adds a build-specific hash to each server function's route. Read the
    # same endpoints that the just-built browser client will use.
    # The string can run straight into other digits, so a match is trimmed to
    # a 64-bit hash that the server binary has too.
    routes = {}
    wasm = site_file(binary, "wasm").read_bytes()
    served = Path(binary).read_bytes()
    for match in re.finditer(rb"/api/([a-z_]+)[0-9]{5,20}", wasm):
        name, path = match[1].decode(), match[0]
        while len(path) > len(name) + 10 and (path not in served or int(path[5 + len(name):]) >= 2**64):
            path = path[:-1]
        path = path.decode()
        if name not in routes or len(path) < len(routes[name]):
            routes[name] = path

    return routes


def exercise(url, password, database):
    routes = client_routes()
    gm, spectator, guest = (Session(url, routes) for _ in range(3))
    assert "Gamemaster sign in" in gm.get("/admin")
    assert gm.call("admin_login", password=password)
    game = gm.call("create_game", game_name="Field Test", team_alloc_rule="user",
                   max_teams_rule=5, starting_cash=100, tag_immunity_secs=0)
    gid = game["id"]
    gm.call("set_active_game", game_id=gid)
    # Only the invite says which game is on and lets anyone sign up.
    newcomer = dict(game_id=gid, player_name="Unverified", phone_contact="0400000008", pin="1234")
    page = guest.get("/")
    assert "Invite code" in page and "Field Test" not in page and 'name="game_id"' not in page
    guest.call("create_player", **newcomer, reject="invite to sign up")
    guest.call("enter_invite", code="WRONG", reject="invite code")
    guest.invited(gm, gid)
    gm.call("admin_rotate_invite_code", game_id=gid)
    assert "doesn’t work for this game" in guest.get("/")
    guest.call("create_player", **newcomer, reject="invite to sign up")
    guest.invited(gm, gid)
    page = guest.get("/")
    assert "Field Test" in page and 'name="game_id"' in page
    info = gm.call("get_admin_game", id=gid)["Authorized"]
    code = info["spectator_code"]
    assert spectator.call("spectator_join", code=code) == code
    print("Game created and activated, spectator joined")

    players = {}
    with contextlib.closing(sqlite3.connect(f"file:{database}?mode=ro", uri=True)) as db:
        for n, team in enumerate(["Red", "Blue", "Green"], 1):
            client = Session(url, routes).invited(gm, gid)
            player = client.call("create_player", game_id=gid, player_name=f"Player {n}",
                                 phone_contact=f"040000000{n}", pin="1234")
            pid = player["id"]
            assert "PhoneConfirm" in client.call("get_session_state")
            if n == 1:
                gm.call("admin_verify_player", player_id=pid)
            else:
                verification = db.execute("SELECT confirmation_code FROM players WHERE id = ?", (pid,)).fetchone()[0]
                assert client.call("confirm_player_phone", code=verification)
            assert "GameSetup" in client.call("get_session_state")
            tid = client.call("create_team", team_name=team)["id"]
            players[tid] = (client, pid)
        assert not db.execute("SELECT 1 FROM comms_queue WHERE status = 'pending'").fetchone()
        assert all(i["body"] == "Phone verification" for i in gm.call("admin_list_comms")["entries"])
    print("Three players verified, three teams created, pending messages cancelled")

    # The server renders before the browser opens its first event stream.
    # Do not show a disconnection warning during that normal startup.
    lobby = client.get("/")
    assert "Waiting for the game to start" in lobby and "You can change teams until it starts" in lobby
    assert "Live updates disconnected" not in lobby and "Verified" not in lobby
    assert "Team name" in lobby and 'name="team_name"' in lobby and "Create team" in lobby
    setup = gm.get(f"/admin/game/{gid}")
    assert "Players choose teams" in setup and 'name="delta"' not in setup
    admin = gm.get("/admin")
    assert "Authorised" not in admin and "Live updates disconnected" not in admin
    # A failed resource embedded in SSR can break hydration even when its panel
    # was rendered successfully on a later pass. They fail on a busy server.
    with ThreadPoolExecutor(8) as pool:
        for path in ("/admin", f"/admin/game/{gid}"):
            pages = pool.map(gm.get, [path] * 40)
            assert not any("missing from context" in page for page in pages), path
    client.call("player_logout")
    assert "LoggedOut" in client.call("get_session_state")
    assert client.call("player_login", identifier="player 3", pin="1234")
    # The session remains usable after a team switch. The abandoned team is pruned.
    red, _, green = players
    client, pid = players.pop(green)
    client.call("select_team", team_id=red)
    assert len(client.call("get_lobby_roster")["teams"]) == 2
    green = client.call("create_team", team_name="Green")["id"]
    players[green] = (client, pid)
    assert len(spectator.call("get_spectator_roster", game_id=gid)["players"]) == 3
    # A pending signup must neither appear on the roster nor survive game completion
    # as a dispatchable verification job.
    guest.call("create_player", **newcomer)
    assert len(spectator.call("get_spectator_roster", game_id=gid)["players"]) == 3
    assert gm.call("admin_get_game_packs_setup", game_id=gid)["enabled_pack_ids"]
    with spectator.client.open(url + "/api/events", timeout=12) as stream:
        assert stream.headers["Content-Type"].startswith("text/event-stream")
        await_event(stream, "ping")
        running = gm.call("admin_start_game", game_id=gid)
        await_event(stream, "game_changed")
    initial = running["hunted_team_id"]
    hunters = [tid for tid in players if tid != initial]
    target, caster = hunters
    hunter, hunter_pid = players[target]
    assert "GameRunning" in hunter.call("get_session_state")
    hunter_page = hunter.get("/")
    assert "holds" in hunter_page and "The Box" in hunter_page and "NFC tag" in hunter_page
    assert "Open to claims" in hunter_page and "Your time" in hunter_page
    assert "Coming in M" not in hunter_page and 'class="game-hud"' in hunter_page
    assert 'name="code"' not in hunter_page and "manual-claim-code" not in hunter_page
    assert "You hold" in players[initial][0].get("/")
    snapshot = gm.call("admin_get_game_pack_snapshot", game_id=gid)
    assert snapshot["cards"]
    guest.call("get_scoreboard", game_id=gid, viewer_mode="player", reject="Unauthorized")
    gm.call("admin_toggle_game_pack", game_id=gid, pack_id="starter-pack",
            enabled="false", reject="frozen")
    guest.call("create_player", game_id=gid, player_name="Late", phone_contact="0400000009",
               pin="1234", reject="no longer open")
    print("Lobby, team switch, game start, SSE and pack snapshot passed")

    claim = gm.call("get_admin_game", id=gid)["Authorized"]["claim_code"]
    assert "Confirm claim" in hunter.get("/claim/" + claim)
    assert "ReadyToClaim" in hunter.call("get_claim_page_state", code=claim)
    with hunter.client.open(url + "/api/events", timeout=12) as stream:
        await_event(stream, "ping")
        new_claim = gm.call("admin_rotate_claim_code", game_id=gid)
        event = await_event(stream, "claim_code_changed")
        assert event == {"type": "claim_code_changed", "game_id": gid}
    assert hunter.call("get_claim_page_state", code=claim) == "InvalidOrExpired"
    claim = new_claim
    assert "ReadyToClaim" in hunter.call("get_claim_page_state", code=claim)
    assert "NeedLogin" in Session(url, routes).call("get_claim_page_state", code=claim)
    assert guest.call("get_claim_page_state", code=claim) == "NeedPhoneConfirm"
    assert "AlreadyHunted" in players[initial][0].call("get_claim_page_state", code=claim)
    with hunter.client.open(url + "/api/events", timeout=12) as stream:
        await_event(stream, "ping")
        hunter.call("claim_box_with_code", code=claim)
        assert await_event(stream, "handoff") == {"type": "handoff", "game_id": gid}
    assert guest.call("get_claim_page_state", code=claim) == "InvalidOrExpired"
    players[caster][0].call("claim_box_with_code", code=claim, reject="already used")
    gm.call("admin_kick_player", player_id=hunter_pid, reject="verified player")
    gm.call("admin_assign_player", game_id=gid, player_id=hunter_pid,
            team_id=caster, reject="verified player")
    empty = gm.call("admin_create_team", game_id=gid, team_name="Empty")["id"]
    gm.call("admin_set_hunted", game_id=gid, team_id=empty, reject="verified player")
    # A second known change acts as a boundary. An extra effects event from the
    # cash adjustment would arrive before the rotation and fail this assertion.
    with hunter.client.open(url + "/api/events", timeout=12) as stream:
        await_event(stream, "ping")
        gm.call("admin_adjust_team_ledger", game_id=gid, team_id=target, currency="cash",
                delta=25, reason="Private adjustment")
        gm.call("admin_rotate_claim_code", game_id=gid)
        await_event(stream, "scores_changed")
        await_event(stream, "claim_code_changed")
    for tid, (session, _) in players.items():
        scores = session.call("get_scoreboard", game_id=gid, viewer_mode="player")
        assert scores["hunted_team_id"] == target
        assert sum(h["ended_at"] is None for h in scores["history"]) == 1
        visible = {t["team_id"]: t["cash"] for t in scores["teams"] if t["cash"] is not None}
        assert visible == {tid: 125 if tid == target else 100}, visible
    scores = spectator.call("get_scoreboard", game_id=gid, viewer_mode="spectator")
    assert sorted(t["cash"] for t in scores["teams"]) == [100, 100, 100, 125]
    print("Claim rollover, holder protection and team cash visibility passed")

    def log(session, viewer="player"):
        return session.call("get_game_log", game_id=gid, viewer_mode=viewer)

    with spectator.client.open(url + "/api/events", timeout=12) as stream:
        await_event(stream, "ping")
        gm.call("admin_create_timed_effect", game_id=gid, kind="curse", label="Brief rule",
                target_team_id=target, source_team_id=caster, duration_secs=2)
        await_event(stream, "effects_changed")
        assert "Brief rule" not in str(log(spectator, "spectator"))
        await_event(stream, "effects_changed")
        revealed = log(spectator, "spectator")
        assert not revealed["active_effects"] and "Brief rule" in str(revealed)
    print("Timed expiry, event delivery and curse reveal passed")

    gm.call("admin_create_timed_effect", game_id=gid, kind="curse", label="Ambiguous",
            duration_secs=30, reject="Select a team")
    gm.call("admin_create_timed_effect", game_id=gid, kind="immunity", label="Extra",
            target_team_id=target, duration_secs=30, reject="Tag immunity")
    label = "Secret movement rule"
    rule = "Walk at a steady pace"
    consequence = "Lose two minutes"
    gm.call("admin_create_timed_effect", game_id=gid, kind="curse", label=label, instructions=rule,
            consequence=consequence,
            target_team_id=target, source_team_id=caster, duration_secs=30)
    target_effect = log(hunter)["active_effects"][0]
    assert target_effect["instructions"] == rule and target_effect["consequence"] == consequence
    assert target_effect["label"] == label and target_effect["source_team_id"] is None
    assert log(players[caster][0])["active_effects"][0]["source_team_id"] == caster
    assert label not in str(log(spectator, "spectator"))
    assert label not in str(log(players[initial][0]))
    spectator_page = spectator.get("/spectate/" + code)
    assert all(text not in spectator_page for text in (label, rule, consequence))
    assert "missing from context" not in spectator_page and "Player 1" in spectator_page
    assert "Live updates disconnected" not in spectator_page
    active_page = hunter.get("/")
    assert rule in active_page and consequence in active_page
    assert label in active_page and 'class="hud-effect"' in active_page
    assert "keep moving" not in active_page
    unrelated = players[initial][0].get("/")
    assert all(text not in unrelated for text in (label, rule, consequence))
    # A dual-role browser must never leak private GM data on a shared spectator screen.
    assert label not in gm.get("/spectate/" + code)
    assert "Private adjustment" not in str(log(players[caster][0]))
    management = gm.get(f"/admin/game/{gid}")
    assert label in management
    for control in ('aria-label="Game sections"', ">Pause<", "Card Studio"):
        assert control in management and control not in active_page and control not in spectator_page
    gm.call("admin_pause_game", game_id=gid)
    assert "Time, claims and plays resume with the game." in hunter.get("/")
    paused = log(hunter)["active_effects"][0]
    assert paused["started_at"] is None and paused["remaining_secs"] > 0
    gm.call("admin_set_hunted", game_id=gid, team_id=caster)
    current = gm.call("get_admin_game", id=gid)["Authorized"]["claim_code"]
    hunter.call("claim_box_with_code", code=current, reject="only be claimed")
    with spectator.client.open(url + "/api/events", timeout=12) as stream:
        await_event(stream, "ping")
        gm.call("admin_resume_game", game_id=gid)
        # Resuming restarts the curse's clock, then says the game is running.
        await_event(stream, "effects_changed")
        await_event(stream, "game_changed")
    after = log(hunter)["active_effects"][0]
    assert after["started_at"] and after["remaining_secs"] == paused["remaining_secs"]
    scores = spectator.call("get_scoreboard", game_id=gid, viewer_mode="spectator")
    assert scores["history"][0]["start_reason"] == "admin_override"
    print("Active curse privacy, pause, handoff, reconnect and resume passed")

    gm.call("admin_rotate_spectator_code", game_id=gid)
    spectator.call("get_scoreboard", game_id=gid, viewer_mode="spectator", reject="Unauthorized")
    assert spectator.call("get_spectator_state", code=code) == "InvalidCode"
    second = gm.call("create_game", game_name="Other", team_alloc_rule="user")["id"]
    gm.call("set_active_game", game_id=second)
    assert "LoggedOut" in hunter.call("get_session_state")
    assert gm.call("get_admin_game", id=gid)["Authorized"]["game"]["status"] == "paused"
    gm.call("admin_resume_game", game_id=gid, reject="Activate")
    gm.call("set_active_game", game_id=gid)
    gm.call("admin_complete_game", game_id=gid)
    pending = next(item for item in gm.call("admin_list_comms")["entries"] if item["to_number"] == "0400000008")
    assert pending["status"] == "failed" and pending["last_error"] == "Game completed"
    guest = Session(url, routes)
    final = guest.call("get_scoreboard", game_id=gid, viewer_mode="player")
    assert final["status"] == "completed"
    assert all(h["ended_at"] is not None for h in final["history"])
    assert not log(guest)["active_effects"] and label in str(log(guest))
    assert "GameCompleted" in hunter.call("get_session_state")
    results = guest.get("/")
    assert "Completed" in results and "Final Results" not in results
    print("Spectator revocation, game switch, public results and final settlement passed")

    # A fresh game with a non-zero immunity rule exercises the same protection
    # through the player summary, the NFC preview and the transactional claim.
    gid = gm.call("create_game", game_name="Immunity", team_alloc_rule="user",
                  tag_immunity_secs=90)["id"]
    gm.call("set_active_game", game_id=gid)
    users = {}
    for n, name in enumerate(["Sun", "Moon"], 1):
        client = Session(url, routes).invited(gm, gid)
        pid = client.call("create_player", game_id=gid, player_name=name,
                          phone_contact=f"041000000{n}", pin="1234")["id"]
        gm.call("admin_verify_player", player_id=pid)
        users[client.call("create_team", team_name=name)["id"]] = client
    holder = gm.call("admin_start_game", game_id=gid)["hunted_team_id"]
    other = next(tid for tid in users if tid != holder)
    hunter = users[other]
    code = gm.call("get_admin_game", id=gid)["Authorized"]["claim_code"]

    def immunity():
        return hunter.call("get_scoreboard", game_id=gid, viewer_mode="player")["immunity_remaining_secs"]

    before = immunity()
    preview = hunter.call("get_claim_page_state", code=code)["ImmunityActive"]
    assert 0 < preview["remaining_secs"] <= before <= 90
    assert preview["server_now"] > 0
    hunter.call("claim_box_with_code", code=code, reject="immunity active")
    assert "Immune " in hunter.get("/") and "Immune " in users[holder].get("/")
    time.sleep(1.1)
    gm.call("admin_pause_game", game_id=gid)
    frozen = immunity()
    assert 0 < frozen < 90 and "Paused · " in hunter.get("/")
    time.sleep(1.1)
    assert immunity() == frozen
    gm.call("admin_set_hunted", game_id=gid, team_id=other)
    assert immunity() == 90
    gm.call("admin_resume_game", game_id=gid)
    assert 0 < immunity() <= 90
    print("Immunity display, blocked claim, pause and fresh protection on handoff passed")


def await_event(stream, expected):
    deadline = time.monotonic() + 12
    while time.monotonic() < deadline:
        line = stream.readline()
        assert line, "SSE unexpectedly closed"
        if line.startswith(b"event:") and line[6:].strip().decode() == expected:
            return
        if line.startswith(b"data:"):
            event = json.loads(line[5:])
            if isinstance(event, dict):
                assert event["type"] == expected, (expected, event)
                return event
    raise TimeoutError(expected)


if __name__ == "__main__":
    with server() as args:
        exercise(*args)
