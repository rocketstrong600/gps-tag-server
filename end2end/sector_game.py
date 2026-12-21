"""Start a disposable game for Echo's sector map. EOF tears down the server."""

import json
import sqlite3
import sys

from live_game import Session, client_routes, server


def cookies(session):
    return [{"name": c.name, "value": c.value, "url": session.base} for c in session.cookies]


with server() as (url, password, db):
    routes = client_routes()
    gm = Session(url, routes)
    gm.call("admin_login", password=password)
    game = gm.call("create_game", game_name="Sector test", team_alloc_rule="user")["id"]
    gm.call("set_active_game", game_id=game)
    players = {}
    for num, name in enumerate(("Red", "Blue"), 1):
        player = Session(url, routes)
        pid = player.call("create_player", game_id=game, player_name=name,
                          phone_contact=f"040000000{num}", pin="1234")["id"]
        gm.call("admin_verify_player", player_id=pid)
        players[name] = dict(team=player.call("create_team", team_name=name)["id"], cookies=cookies(player))
    gm.call("admin_start_game", game_id=game)
    # An Echo answer Red already has, naming a sector the Gamemaster has
    # since removed: the answer keeps the sector as it was.
    lagoon = [[145.777, -16.9196], [145.779, -16.9196], [145.779, -16.9176], [145.777, -16.9176]]
    with sqlite3.connect(db) as conn:
        conn.execute(
            "INSERT INTO team_intel_reports(game_id, team_id, kind, title, summary, payload_json)"
            " VALUES (?, ?, 'sector', 'Echo', 'The Box is in Lagoon.', ?)",
            (game, players["Red"]["team"],
             json.dumps({"sectors": [{"id": 99, "name": "Lagoon", "outline": lagoon}]})),
        )
    print("FIXTURE " + json.dumps(dict(url=url, game=game, routes=routes, admin=cookies(gm),
                                       red=players["Red"])), flush=True)
    sys.stdin.read()
