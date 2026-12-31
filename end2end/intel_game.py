"""Start a disposable game where Red and Green hunt with power-ups that tell
them things and Blue holds The Box. A line `answer <team> <card>` on stdin has
that team send the proof the card asks it for, and the Gamemaster approve it;
the reply is `ANSWERED`. EOF tears down the server.

A test Box reports where The Box is, over the real MQTT transport: see
live_box.py for building it. A local stub stands in for Google Maps, and the
first time it's asked for a place's name it fails.
"""

import json
import shutil
import sqlite3
import sys
import tempfile
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

from live_box import TestBox, eventually, public_key
from live_game import ROOT, Session, TestServer, card_step, free_port
from media_upload import routes as media_routes, upload

# The Box waits on the Cairns Esplanade.
BOX_AT = dict(latitude=-16.9186, longitude=145.7781)
# A street lamp, 240 by 320.
PHOTO = (ROOT / "end2end/photo.jpg").read_bytes()
# Where each team says it is.
PLACES = dict(Red=(-16.9200, 145.7770), Blue=(-16.9186, 145.7781), Green=(-16.9226, 145.7741))


class Google(BaseHTTPRequestHandler):
    """Its Places API, with one restaurant a street from The Box."""
    named = False

    def log_message(self, *args):
        pass

    def reply(self, status, body):
        data = json.dumps(body).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_POST(self):
        asked = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        centre = asked["locationRestriction"]["circle"]["center"]
        assert self.path == "/v1/places:searchNearby" and self.headers["X-Goog-Api-Key"] == "test-key", self.path
        assert "restaurant" in asked["includedTypes"] and centre == BOX_AT, asked
        self.reply(200, dict(places=[dict(id="reef-1", displayName=dict(text="Reef Grill"), primaryType="seafood_restaurant",
                                          location=dict(latitude=-16.9196, longitude=145.7781))]))

    def do_GET(self):
        assert self.path == "/v1/places/reef-1" and self.headers["X-Goog-Api-Key"] == "test-key", self.path
        if not Google.named:
            Google.named = True
            return self.reply(503, dict(error=dict(code=503, message="Try later.")))
        self.reply(200, dict(displayName=dict(text="Reef Grill"), attributions=[dict(provider="Reef Guide")]))


def cookies(session):
    return [{"name": c.name, "value": c.value, "url": session.base} for c in session.cookies]


def answer(gm, game, team, title):
    """`team` sees what `title` asks of it, and sends it."""
    player = team["session"]
    # The newest, since the team may hold one to play as well.
    instance = max(c["instance_id"] for c in player.call("get_team_table")["cards"]
                   if c["face"]["card"]["title"] == title)
    player.call("acknowledge_card", instance_id=instance)
    if title == "Radar":
        fix = dict(lat=team["at"][0], lon=team["at"][1], accuracy_m=9, age_ms=0)
        player.call("submit_answer", as_json=True, instance_id=instance, checkpoint_id="default", text=None, gps=fix)
    else:
        token = player.call("open_capture", as_json=True, subject=card_step(instance))["token"]
        status, _, body = upload(player, token, ("image/jpeg", PHOTO), json.dumps(dict(width=240, height=320)))
        assert status == 200, (status, body)
        sent = json.loads(body)["submission_id"]
        # The server has no Decision Model key, so the photo waits for the Gamemaster.
        eventually(lambda: any(item["attempt"]["id"] == sent for item in gm.call("admin_review_queue", game_id=game)))
        gm.call("admin_review_submission", as_json=True, game_id=game, submission_id=sent,
                ruling=dict(Approve=dict(option=None)))


def outline(west, south, size=0.004):
    return json.dumps([[west, south], [west + size, south], [west + size, south + size], [west, south + size]])


google = ThreadingHTTPServer(("127.0.0.1", free_port()), Google)
threading.Thread(target=google.serve_forever, daemon=True).start()
config = (f'google_places_key = "test-key"\ngoogle_places_base = "http://127.0.0.1:{google.server_port}"\n'
          'places_api_urls = []\n')

with TestServer(config) as srv, tempfile.TemporaryDirectory(prefix="test-box-") as keys:
    url, password, db = srv.url, srv.password, srv.db
    routes = media_routes()
    shutil.copytree(ROOT / "packs/cairns-city", db.parent / "packs/cairns-city")
    gm = Session(url, routes)
    gm.call("admin_login", password=password)
    game = gm.call("create_game", game_name="Intel test", team_alloc_rule="user", starting_cash=900)["id"]
    gm.call("set_active_game", game_id=game)
    gm.call("admin_toggle_game_pack", game_id=game, pack_id="cairns-city", enabled="true")
    teams = {}
    for num, name in enumerate(("Red", "Blue", "Green"), 1):
        player = Session(url, routes).invited(gm, game)
        pid = player.call("create_player", game_id=game, player_name=name,
                          phone_contact=f"040000000{num}", pin="1234")["id"]
        gm.call("admin_verify_player", player_id=pid)
        teams[name] = dict(team=player.call("create_team", team_name=name)["id"], session=player, at=PLACES[name])
    with sqlite3.connect(db) as conn:
        conn.execute("UPDATE game_card_types SET starting = 0 WHERE kind = 'challenge'")
        for name, west in (("Esplanade", 145.7761), ("Marina", 145.7801)):
            conn.execute("INSERT INTO game_sectors(game_id, name, outline_json) VALUES (?, ?, ?)",
                         (game, name, outline(west, -16.9206)))
    blue = teams["Blue"]["team"]
    if gm.call("admin_start_game", game_id=game)["hunted_team_id"] != blue:
        gm.call("admin_set_hunted", game_id=game, team_id=blue)

    gm.call("admin_register_box_key", box_id="testbox", public_key=public_key(keys))
    box = TestBox(db, keys)
    box.expect("set_claim_nfc")
    now = int(time.time())
    box.send("telemetry", dict(ts_unix=now, fix=dict(BOX_AT, accuracy_m=5, utc_ms=now * 1000)))
    eventually(lambda: (gm.call("admin_list_boxes")[0]["telemetry"] or {}).get("fix"))

    cards = {(row["pack_id"], row["card"]["id"]): row["game_card_id"]
             for row in gm.call("admin_list_game_cards", game_id=game)}
    held = {"Red": ("dowsing", "echo", "farsighted", "nearsighted", "scrying", "take-out", "thermometer"),
            "Blue": ("decoy", "projection", "radar")}
    for name, keys_held in held.items():
        for key in keys_held:
            gm.call("admin_grant_card", game_id=game, team_id=teams[name]["team"],
                    game_card_id=cards["cairns-city", key])
    # Blue has already answered a Scrying and a Radar, and Red has found a place
    # on OpenStreetMap, so Red has those reports from the start. The Scrying is
    # the starter pack's: a dark card with no details face.
    uploads = db.parent / "uploads" / str(game)
    uploads.mkdir(parents=True, exist_ok=True)
    (uploads / "photo.jpg").write_bytes(PHOTO)
    shared = (("starter-pack", "powerup-scrying", "Scrying", "photo", dict(media_path=f"{game}/photo.jpg",
                                                                          mime_type="image/jpeg", bytes=len(PHOTO))),
              ("cairns-city", "radar", "Radar", "gps", dict(lat=-16.9200, lon=145.7770, accuracy_m=9, located_at=now)))
    for pack, key, title, capture, evidence in shared:
        gm.call("admin_grant_card", game_id=game, team_id=blue, game_card_id=cards[pack, key])
        with sqlite3.connect(db) as conn:
            instance = conn.execute("SELECT max(id) FROM game_card_instances").fetchone()[0]
            row = dict(asked_by="card", game_id=game, team_id=blue, subject_id=instance, step_id="default", capture=capture,
                       status="approved", decided_by="gm", decided_at=now + 60, **evidence)
            sent = conn.execute(f"INSERT INTO submissions({', '.join(row)}) VALUES ({', '.join('?' * len(row))})",
                                tuple(row.values())).lastrowid
            conn.execute(
                "INSERT INTO team_intel_reports(game_id, team_id, card_instance_id, submission_id, kind, title, summary)"
                " VALUES (?, ?, ?, ?, 'shared_evidence', ?, ?)",
                (game, teams["Red"]["team"], instance, sent, title, f"Blue answered {title}."))
            conn.execute("UPDATE game_card_instances SET closed_at = max(acquired_at, ?), closed_reason = 'completed'"
                         " WHERE id = ?", (now + 60, instance))
    with sqlite3.connect(db) as conn:
        # The Radar went out before Blue took The Box, so its place shows.
        conn.execute("UPDATE box_holds SET started_at = ? WHERE team_id = ?", (now + 30, blue))
        conn.execute(
            "INSERT INTO team_intel_reports(game_id, team_id, kind, title, summary, payload_json)"
            " VALUES (?, ?, 'nearest_place', 'Take-Out', ?, ?)",
            (game, teams["Red"]["team"], "The nearest restaurant to The Box is Coral Diner.",
             json.dumps(dict(place_type="restaurant", name="Coral Diner"))))
    print("FIXTURE " + json.dumps(dict(url=url, game=game, routes=routes, admin=cookies(gm),
                                       **{name.lower(): dict(team=t["team"], cookies=cookies(t["session"]))
                                          for name, t in teams.items()})), flush=True)
    for line in sys.stdin:
        _, name, title = line.split()
        answer(gm, game, teams[name], title)
        print("ANSWERED", flush=True)
    box.disconnect()
