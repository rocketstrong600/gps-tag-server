"""Start a disposable game for the camera tests. EOF tears down the server.

One team holds a challenge of each kind the evidence sheet handles: a photo,
a short clip, a typed answer and a location with a GPS rule, and a second
photo for a phone that refuses the camera. The other team holds two cards with
steps: photos in order, and one of each kind in any order. The server has no Decision Model
key, so the photo and the clip wait for the Gamemaster, while the location is
judged on the spot.
"""

import json
import shutil
import sqlite3
import sys

from live_game import ROOT, Session, client_routes, server

# The Esplanade Lagoon. The test's phone reports somewhere well away from it.
LAGOON = """
[[cards]]
id = "lagoon"
kind = "challenge"
category = "Tourist"
template = "challenge_tourist"
title = "Lagoon Dip"
body = "Stand by the Esplanade Lagoon."

[cards.economy]
reward_cash = 40
reward_time_secs = 0

[cards.verify]
capture = "gps"
reviewer = "auto_gps"
allow_appeal = true
gps_rule = { lat = -16.9190, lon = 145.7781, radius_m = 50.0 }

[[cards]]
id = "city-loop"
kind = "challenge"
category = "Treasure Hunt"
template = "challenge_treasure_hunt"
title = "City Loop"
body = "Visit all three, in whichever order suits you."
checkpoint_mode = "any_order"

[cards.economy]
reward_cash = 0
reward_time_secs = 0
""" + "".join(f"""
[[cards.checkpoints]]
id = "{id}"
label = "{label}"
reward_cash = 30

[cards.checkpoints.verify]
capture = "{capture}"
reviewer = "gm_only"
""" for id, label, capture in (("library", "Library", "photo"), ("plaque", "Plaque", "text"), ("bridge", "Bridge", "video")))


def cookies(session):
    return [{"name": c.name, "value": c.value, "url": session.base} for c in session.cookies]


with server() as (url, password, db):
    routes = client_routes()
    packs = db.parent / "packs"
    shutil.copytree(ROOT / "packs/cairns-city", packs / "cairns-city")
    cairns = packs / "cairns-city/cards.toml"
    text = cairns.read_text()
    # A clip that stops itself after three seconds, so the test needn't wait.
    traffic = text.index('id = "traffic"')
    end = text.index("[[cards]]", traffic)
    clip = text[traffic:end].replace("min_secs = 5", "min_secs = 1").replace("max_secs = 60", "max_secs = 3")
    text = text[:traffic] + clip + text[end:] + LAGOON
    # The photo asks the team to label it, as Pictionary does.
    monument = text.index('id = "monument"')
    text = (text[:monument] + text[monument:].replace(
        'capture = "photo"', 'capture = "photo"\nlabel_prompt = "Which monument is it?"', 1))
    cairns.write_text(text)

    gm = Session(url, routes)
    gm.call("admin_login", password=password)
    game = gm.call("create_game", game_name="Camera test", team_alloc_rule="user",
                   starting_cash=500, tag_immunity_secs=0)["id"]
    gm.call("set_active_game", game_id=game)
    gm.call("admin_toggle_game_pack", game_id=game, pack_id="cairns-city", enabled="true")
    # Only the cards this test grants, so without the one every team holds.
    gm.call("admin_set_game_card_included", game_id=game, pack_id="cairns-city",
            card_id="photo-tag", included="false")
    teams = []
    for num, name in enumerate(("Red", "Blue"), 1):
        player = Session(url, routes).invited(gm, game)
        pid = player.call("create_player", game_id=game, player_name=name,
                          phone_contact=f"040000000{num}", pin="1234")["id"]
        gm.call("admin_verify_player", player_id=pid)
        team = player.call("create_team", team_name=name)["id"]
        teams.append(dict(team=team, name=name, cookies=cookies(player)))
    with sqlite3.connect(db) as conn:
        conn.execute("UPDATE game_card_types SET starting = 0 WHERE kind = 'challenge'")
        conn.execute("UPDATE teams SET photo_jpeg = ?", ((ROOT / "end2end/photo.jpg").read_bytes(),))
    gm.call("admin_start_game", game_id=game)
    red = teams[0]
    cards = gm.call("admin_list_game_cards", game_id=game)
    for key in ("monument", "traffic", "example-riddle", "lagoon", "pelican"):
        card = next(row for row in cards if row["card"]["id"] == key)
        gm.call("admin_grant_card", game_id=game, team_id=red["team"], game_card_id=card["game_card_id"])
    for key in ("rainbows", "city-loop"):
        card = next(row for row in cards if row["card"]["id"] == key)
        gm.call("admin_grant_card", game_id=game, team_id=teams[1]["team"], game_card_id=card["game_card_id"])
    print("FIXTURE " + json.dumps(dict(url=url, game=game, admin=cookies(gm), red=red, blue=teams[1])), flush=True)
    sys.stdin.read()
