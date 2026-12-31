"""Start a disposable game whose Decision Model is a local stub, for the
decisions test. Commands come in on stdin, one per line:

  restart   stop the server and start it again on the same address and database

Each is answered with a line on stdout. EOF tears everything down.

The stub answers each card by its title, which the worker sends as the first
line of the task: every question passes for one card, fails for another and is
a coin toss for a third. No request for *Slow Proof* returns before the
server is stopped, so the restart has to pick it up again. The stub says
`IMAGE` when it receives a photo, so a test knows the photo was judged.
"""

import json
import shutil
import sqlite3
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

from live_game import ROOT, Session, TestServer, client_routes, free_port

CARDS = """
[[cards]]
id = "e2e-statue"
kind = "challenge"
category = "Tourist"
template = "challenge_tourist"
title = "Statue Spotter"
body = "Take a photo of a statue."

[cards.economy]
reward_cash = 20
reward_time_secs = 0

[cards.verify]
capture = "photo"
reviewer = "ai_with_gm_fallback"

[[cards.verify.checks]]
id = "statue"
question = "Does the photo show a statue?"
"""

TEXT_CARD = """
[[cards]]
id = "{id}"
kind = "challenge"
category = "Tourist"
template = "challenge_tourist"
title = "{title}"
body = "{body}"

[cards.economy]
reward_cash = 30
reward_time_secs = 0

[cards.verify]
capture = "text"
reviewer = "ai_with_gm_fallback"
allow_appeal = true

[[cards.verify.checks]]
id = "correct"
question = "{question}"
"""

TEXT_CARDS = [
    ("e2e-riddle", "Riddle Me", "What has keys but can't open locks?",
     "Does the answer name a piano or a keyboard?"),
    ("e2e-coin", "Coin Toss", "Call heads or tails.", "Did the team call it right?"),
    ("e2e-slow", "Slow Proof", "Type anything.", "Did the team type something?"),
]

# The probability of yes for every question, by card title.
ANSWERS = {"Statue Spotter": 0.97, "Riddle Me": 0.02, "Coin Toss": 0.5, "Slow Proof": 0.97}

hung = threading.Event()
release = threading.Event()


class Stub(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        texts = [block.get("text", "") for block in body["input"]]
        if any(block["type"] == "image" and block.get("mime_type") == "image/jpeg"
               and block.get("data") for block in body["input"]):
            print("IMAGE", flush=True)
        title = next(
            (t.split("\n", 1)[0].removeprefix("The team's challenge: ")
             for t in texts if t.startswith("The team's challenge: ")), "")
        if title == "Slow Proof" and not release.is_set():
            if not hung.is_set():
                hung.set()
                print("HUNG", flush=True)
            # Held until the server that asked has gone.
            release.wait(60)
            self.send_response(503)
            self.end_headers()
            return
        p = ANSWERS[title]
        answers = {key: {"type": "noul", "noul": p, "confidence": 0.9}
                   for key in body["questions"]}
        reply = json.dumps({"answers": answers, "usage": {"total_input_tokens": 300}}).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(reply)))
        self.end_headers()
        self.wfile.write(reply)


def cookies(session):
    return [{"name": c.name, "value": c.value, "url": session.base} for c in session.cookies]


stub = ThreadingHTTPServer(("127.0.0.1", free_port()), Stub)
threading.Thread(target=stub.serve_forever, daemon=True).start()
config = (f'decision_api_key = "test-key"\n'
          f'decision_api_base = "http://127.0.0.1:{stub.server_port}"\n')

with TestServer(config) as srv:
    routes = client_routes()
    packs = srv.work / "packs"
    shutil.copytree(ROOT / "packs/cairns-city", packs / "cairns-city")
    cairns = packs / "cairns-city/cards.toml"
    cairns.write_text(cairns.read_text() + CARDS + "".join(
        TEXT_CARD.format(id=i, title=t, body=b, question=q) for i, t, b, q in TEXT_CARDS))

    gm = Session(srv.url, routes)
    gm.call("admin_login", password=srv.password)
    game = gm.call("create_game", game_name="Decisions test", team_alloc_rule="user",
                   starting_cash=500, tag_immunity_secs=0)["id"]
    gm.call("set_active_game", game_id=game)
    gm.call("admin_toggle_game_pack", game_id=game, pack_id="cairns-city", enabled="true")
    # Only the cards this test grants, so without the one every team holds.
    gm.call("admin_set_game_card_included", game_id=game, pack_id="cairns-city",
            card_id="photo-tag", included="false")
    teams = []
    for num, name in enumerate(("Red", "Blue"), 1):
        player = Session(srv.url, routes).invited(gm, game)
        pid = player.call("create_player", game_id=game, player_name=name,
                          phone_contact=f"040000000{num}", pin="1234")["id"]
        gm.call("admin_verify_player", player_id=pid)
        team = player.call("create_team", team_name=name)["id"]
        teams.append(dict(team=team, cookies=cookies(player)))
    with sqlite3.connect(srv.db) as conn:
        conn.execute("UPDATE game_card_types SET starting = 0 WHERE kind = 'challenge'")
    gm.call("admin_start_game", game_id=game)
    red = teams[0]
    cards = gm.call("admin_list_game_cards", game_id=game)
    for key in ("e2e-statue", "e2e-riddle", "e2e-coin", "e2e-slow"):
        card = next(row for row in cards if row["card"]["id"] == key)
        gm.call("admin_grant_card", game_id=game, team_id=red["team"], game_card_id=card["game_card_id"])
    print("FIXTURE " + json.dumps(dict(url=srv.url, game=game, admin=cookies(gm), red=red)),
          flush=True)
    for line in sys.stdin:
        if line.strip() == "restart":
            srv.stop()
            release.set()
            # Still leased for minutes, so only recovery at startup can
            # decide it within the test's window.
            with sqlite3.connect(srv.db) as conn:
                (lease,) = conn.execute(
                    "SELECT next_attempt_at - unixepoch() FROM submissions WHERE status = 'pending'"
                ).fetchone()
            assert lease > 60, f"Slow Proof's lease has {lease} s left"
            srv.start()
            print("RESTARTED", flush=True)
    release.set()
stub.shutdown()
