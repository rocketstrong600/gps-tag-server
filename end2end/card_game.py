"""Start a disposable card game for Playwright. EOF tears down the server."""

import json
import shutil
import sqlite3
import sys

from live_game import ROOT, Session, client_routes, server


def cookies(session):
    return [{"name": c.name, "value": c.value, "url": session.base} for c in session.cookies]


with server() as (url, password, db):
    routes = client_routes()
    packs = db.parent / "packs"
    shutil.copytree(ROOT / "packs/cairns-city", packs / "cairns-city")
    # Every purchase rolls a backfire in this fixture, and only the Hunted can
    # be hit, so the outcome doesn't rely on random draws.
    starter = packs / "starter-pack/cards.toml"
    starter.write_text(starter.read_text().replace("can_backfire = false", "can_backfire = true"))
    cairns = packs / "cairns-city/cards.toml"
    cairns.write_text("[[cards]]".join(
        section for section in cairns.read_text().split("[[cards]]") if 'kind = "curse"' not in section
    ))
    gm = Session(url, routes)
    gm.call("admin_login", password=password)
    game = gm.call("create_game", game_name="Card test", team_alloc_rule="user",
                   starting_cash=900, tag_immunity_secs=0)["id"]
    gm.call("set_active_game", game_id=game)
    gm.call("admin_toggle_game_pack", game_id=game, pack_id="cairns-city", enabled="true")
    players = {}
    for num, name in enumerate(("Red", "Blue", "Green"), 1):
        player = Session(url, routes).invited(gm, game)
        pid = player.call("create_player", game_id=game, player_name=name,
                          phone_contact=f"040000000{num}", pin="1234")["id"]
        gm.call("admin_verify_player", player_id=pid)
        team = player.call("create_team", team_name=name)["id"]
        # A teammate on a second phone, to watch the team's table change.
        mate = Session(url, routes).invited(gm, game)
        mid = mate.call("create_player", game_id=game, player_name=name + " 2",
                        phone_contact=f"040000001{num}", pin="1234")["id"]
        gm.call("admin_verify_player", player_id=mid)
        mate.call("select_team", team_id=team)
        players[team] = dict(team=team, name=name, cookies=cookies(player), mate=cookies(mate))
    gm.call("admin_create_team", game_id=game, team_name="Empty")
    with sqlite3.connect(db) as conn:
        conn.execute("UPDATE game_card_types SET starting = 0 WHERE kind = 'challenge'")
        conn.execute("UPDATE game_card_types SET odds_json = json_set(odds_json, '$.steps', json(?)) WHERE kind = 'curse'",
                     (json.dumps([dict(spend=50, rarity=20, backfire=1), dict(spend=350, rarity=95, backfire=1)]),))
    holder = gm.call("admin_start_game", game_id=game)["hunted_team_id"]
    buyer, other = [team for team in players if team != holder]
    cards = gm.call("admin_list_game_cards", game_id=game)
    for team, key in [(buyer, "rainbows"), (other, "good-boy")]:
        card = next(row for row in cards if row["card"]["id"] == key)
        gm.call("admin_grant_card", game_id=game, team_id=team, game_card_id=card["game_card_id"])
    code = gm.call("get_admin_game", id=game)["Authorized"]["claim_code"]
    print("FIXTURE " + json.dumps(dict(url=url, game=game, routes=routes, admin=cookies(gm),
                                       holder=holder, buyer=players[buyer], other=players[other],
                                       code=code)), flush=True)
    sys.stdin.read()
