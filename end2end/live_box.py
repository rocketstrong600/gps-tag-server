"""Run with Python 3.11+ after cargo leptos build and, in the sibling
gps-tag-box checkout, cargo --config .cargo/local-deps.toml build --example test_box
(so the test peer speaks this checkout's box-proto).

The test peer uses the real MQTT transport and logs in with its own identity
key, which the Gamemaster registers first. No physical device is involved.
"""

import contextlib
import json
import os
import queue
import sqlite3
import subprocess
import threading
import time
import tempfile
import tomllib
import urllib.error
import urllib.request

from live_game import ROOT, Session, client_routes, server

# TEST_BOX names the built peer when this checkout is a worktree elsewhere.
BOX = os.environ.get("TEST_BOX") or ROOT.parent / "gps-tag-box/target/debug/examples/test_box"


def public_key(data_dir):
    """Makes the test Box's identity key in data_dir and returns its public half."""
    env = dict(os.environ, TEST_BOX_DATA_DIR=str(data_dir))
    return subprocess.run([BOX, "public-key"], env=env, capture_output=True, text=True,
                          check=True).stdout.strip()


class TestBox:
    def __init__(self, database, data_dir):
        cfg = tomllib.loads((database.parent / "Config.toml").read_text())
        env = dict(os.environ, TEST_MQTT_PORT=cfg["mqtt_bind"].split(":")[-1],
                   TEST_BOX_DATA_DIR=str(data_dir))
        self.proc = subprocess.Popen(
            [BOX], env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True
        )
        self.messages = queue.Queue()
        self.reader = threading.Thread(target=self.receive, daemon=True)
        self.reader.start()

    def receive(self):
        for line in self.proc.stdout:
            message = json.loads(line)
            # Sent on every connection and whenever a Box curse changes, so its
            # place among the others isn't fixed.
            if "sync_curses" not in message:
                self.messages.put(message)

    def expect_nothing(self, seconds):
        try:
            message = self.messages.get(timeout=seconds)
        except queue.Empty:
            return
        raise AssertionError(f"Expected no command, received {list(message)}")

    def expect(self, kind):
        try:
            message = self.messages.get(timeout=7)
        except queue.Empty:
            raise TimeoutError(f"Box did not receive {kind}") from None
        assert kind in message, f"Expected {kind}, received {list(message)}"
        return message[kind]

    def send(self, kind, data):
        print(json.dumps({kind: data}), file=self.proc.stdin, flush=True)

    def disconnect(self):
        # Abrupt loss exercises MQTT's Last Will notification.
        if self.proc.returncode is not None:
            return
        self.proc.terminate()
        self.proc.wait(timeout=5)
        self.reader.join(timeout=5)
        self.proc.stdin.close()
        self.proc.stdout.close()


def eventually(condition):
    deadline = time.monotonic() + 5
    while time.monotonic() < deadline:
        if condition():
            return
        time.sleep(0.05)
    raise AssertionError("Timed out waiting for server state")


def exercise(url, password, database):
    routes = client_routes()
    gm = Session(url, routes)
    assert gm.call("admin_login", password=password)

    def create(name):
        game = gm.call("create_game", game_name=name, team_alloc_rule="user", starting_cash=100)
        gm.call("set_active_game", game_id=game["id"])
        return game["id"]

    # Leave an older verification ahead of the new game's messages while offline.
    old = create("Prior")
    Session(url, routes).invited(gm, old).call("create_player", game_id=old, player_name="Earlier",
                                               phone_contact="0400000009", pin="1234")
    gid = create("Current")
    spectator = Session(url, routes)

    def info():
        return gm.call("get_admin_game", id=gid)["Authorized"]

    def public():
        return spectator.call("get_spectator_boxes", game_id=gid)

    spectator.call("spectator_join", code=info()["spectator_code"])
    with contextlib.ExitStack() as stack:
        db = sqlite3.connect(f"file:{database}?mode=ro", uri=True)
        stack.callback(db.close)
        keys = stack.enter_context(tempfile.TemporaryDirectory(prefix="test-box-"))
        key = public_key(keys)

        # A Box with no registered key is refused, and downloads need a Box's token.
        box = TestBox(database, keys)
        stack.callback(box.disconnect)
        box.expect_nothing(3)
        assert not gm.call("admin_list_boxes")
        for headers in ({}, {"Authorization": "Bearer not-a-token"}):
            request = urllib.request.Request(url + "/api/box/logic.sha256", headers=headers)
            try:
                urllib.request.urlopen(request)
                raise AssertionError("A download without a Box token was served")
            except urllib.error.HTTPError as refused:
                assert refused.code == 401, refused.code

        # Once registered, the waiting Box logs in on its next retry.
        gm.call("admin_register_box_key", box_id="testbox", public_key=key)
        assert gm.call("admin_list_box_keys")[0]["public_key"] == key
        assert box.expect("set_claim_nfc")["code"] == info()["claim_code"]
        print("Unregistered Box refused, token-less downloads refused, registered Box connected")
        assert not public()
        teams = {}
        for idx in [1, 2]:
            player = Session(url, routes).invited(gm, gid)
            phone = f"040000000{idx}"
            player.call("create_player", game_id=gid, player_name=f"Player {idx}",
                        phone_contact=phone, pin="1234")
            sms = box.expect("send_sms")
            assert sms["to"] == phone, "Dispatched a verification to the wrong player"
            eventually(lambda: db.execute(
                "SELECT status FROM comms_queue WHERE to_number = ?", (phone,)
            ).fetchone()[0] == "sent")
            assert player.call("confirm_player_phone", code=sms["text"][-6:])
            team = player.call("create_team", team_name=f"Team {idx}")
            teams[team["id"]] = player
        gm.call("admin_send_sms", to_number="0400 000-001", text="Test message")
        assert box.expect("send_sms")["to"] == "0400000001"
        gm.call("admin_place_call", to_number="0400 000 001", clip_name="alert_tone.wav",
                fallback_sms="Test fallback")
        call = box.expect("place_call")
        assert call["to"] == "0400000001" and call["clip_url"].startswith(url + "/")
        assert box.expect("send_sms")["text"] == "Test fallback"
        assert gm.call("admin_power_off_box", box_id="testbox")["ok"]
        assert box.expect("power_off") == {"wake_on_nfc": True}
        print("Active-game verification, SMS acknowledgement, call fallback and power-off passed")

        game = gm.call("admin_start_game", game_id=gid)
        code = info()["claim_code"]
        assert box.expect("set_claim_nfc") == {"code": code, "uri": url + "/claim/" + code}
        hunter = next(p for tid, p in teams.items() if tid != game["hunted_team_id"])
        hunter.call("claim_box_with_code", code=code)
        assert box.expect("set_claim_nfc")["code"] == info()["claim_code"] != code
        assert box.expect("play_sound")["name"] == "success"
        box.disconnect()
        eventually(lambda: not gm.call("admin_list_boxes")[0]["online"])
        gm.call("admin_rotate_claim_code", game_id=gid)
        box = TestBox(database, keys)
        stack.callback(box.disconnect)
        assert box.expect("set_claim_nfc")["code"] == info()["claim_code"]
        print("NFC sync at start, claim and reconnect after offline rotation passed")

        gm.call("admin_create_timed_effect", game_id=gid, kind="curse", label="Test",
                target_team_id=game["hunted_team_id"], duration_secs=60)
        # The activation second is deliberately excluded from the spectator window.
        time.sleep(1.1)
        now = int(time.time())
        for when in [now - 100, now]:
            fix = dict(latitude=-33.88, longitude=151.2, utc_ms=when * 1000)
            box.send("telemetry", dict(ts_unix=now, fix=fix))
            eventually(lambda: (gm.call("admin_list_boxes")[0]["telemetry"] or {})
                       .get("fix", {}).get("utc_ms") == when * 1000)
            assert bool(public()[0]["fix"]) == (when == now)
        events = [
            {"sms_received": {"from": "0400000001", "text": "private"}},
            {"nfc_written": {"summary": "private"}},
            {"curse_violation": {"curse_id": 1, "accel_mg": 2222, "gyro_dps": 77, "speed_mps": 9.1}},
            {"ribbon_lock_changed": {"pulled": True}},
        ]
        for idx, event in enumerate(events):
            msg = dict(event_id=f"event{idx}", occurred_at_unix=now if idx != 3 else now - 100,
                       event=event)
            for _ in range(2):
                box.send("event", msg)
                assert box.expect("ack_event")["event_id"] == msg["event_id"]
        assert db.execute("SELECT COUNT(*) FROM box_events").fetchone()[0] == 4
        recent = {e["event_id"]: e["event"] for e in public()[0]["recent_events"]}
        assert set(recent) == {"event1", "event2"}
        assert recent["event1"]["nfc_written"]["summary"] == ""
        violation = recent["event2"]["curse_violation"]
        assert all(violation[key] is None for key in ("accel_mg", "gyro_dps", "speed_mps"))
        print("GPS timestamps, event replay, acknowledgement and redaction passed")

        gm.call("set_active_game", game_id=old)
        assert not public()
        eventually(lambda: db.execute(
            "SELECT status FROM comms_queue WHERE game_id = ?", (old,)
        ).fetchone()[0] == "sent")
        gm.call("set_active_game", game_id=gid)
        assert not public()[0]["fix"]
        gm.call("admin_complete_game", game_id=gid)
        assert not public()
        print("Reactivation, deferred verification and completion privacy passed")

        # Removing the key revokes the Box: the server forgets it and ignores what it sends.
        gm.call("admin_remove_box_key", box_id="testbox")
        assert not gm.call("admin_list_boxes")
        now = int(time.time())
        box.send("telemetry", dict(ts_unix=now, fix=dict(latitude=-33.88, longitude=151.2,
                                                         utc_ms=now * 1000)))
        time.sleep(0.5)
        assert not gm.call("admin_list_boxes")
        print("A removed Box is ignored")


if __name__ == "__main__":
    with server() as args:
        exercise(*args)
