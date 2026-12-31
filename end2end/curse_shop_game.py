"""Start a disposable game, still in setup, for the Curse Shop's odds. EOF tears down the server."""

import json
import shutil
import sys

from live_game import ROOT, Session, client_routes, server


def cookies(session):
    return [{"name": c.name, "value": c.value, "url": session.base} for c in session.cookies]


with server() as (url, password, db):
    routes = client_routes()
    # The starter pack's only curse can't backfire.
    shutil.copytree(ROOT / "packs/cairns-city", db.parent / "packs/cairns-city")
    gm = Session(url, routes)
    gm.call("admin_login", password=password)
    game = gm.call("create_game", game_name="Curse Shop test", team_alloc_rule="user", starting_cash=900)["id"]
    gm.call("set_active_game", game_id=game)
    gm.call("admin_toggle_game_pack", game_id=game, pack_id="cairns-city", enabled="true")
    players = {}
    for num, name in enumerate(("Red", "Blue"), 1):
        player = Session(url, routes).invited(gm, game)
        pid = player.call("create_player", game_id=game, player_name=name,
                          phone_contact=f"040000000{num}", pin="1234")["id"]
        gm.call("admin_verify_player", player_id=pid)
        team = player.call("create_team", team_name=name)["id"]
        players[name] = dict(cookies=cookies(player), team=team)
    print("FIXTURE " + json.dumps(dict(url=url, game=game, routes=routes, admin=cookies(gm),
                                       red=players["Red"])), flush=True)
    sys.stdin.read()
