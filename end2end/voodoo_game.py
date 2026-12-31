"""Start a disposable game with cairns-city + a Harbour sector and deal Voodoo Doll to Red (Hunted)."""

import json
import shutil
import sqlite3
import sys
import time

from live_game import ROOT, Session, TestServer, client_routes


def cookies(session):
    return [{"name": c.name, "value": c.value, "url": session.base} for c in session.cookies]


srv = TestServer()
shutil.copytree(ROOT / "packs/cairns-city", srv.work / "packs/cairns-city")
with srv:
    url, password, db = srv.url, srv.password, srv.db
    routes = client_routes()
    gm = Session(url, routes)
    gm.call("admin_login", password=password)
    game = gm.call("create_game", game_name="Voodoo test", team_alloc_rule="user", tag_immunity_secs=0)["id"]
    gm.call("set_active_game", game_id=game)
    gm.call("admin_toggle_game_pack", game_id=game, pack_id="cairns-city", enabled="true")
    gm.call("admin_toggle_game_pack", game_id=game, pack_id="starter-pack", enabled="false")
    players = {}
    for num, name in enumerate(("Red", "Blue"), 1):
        player = Session(url, routes).invited(gm, game)
        pid = player.call("create_player", game_id=game, player_name=name,
                          phone_contact=f"040000000{num}", pin="1234")["id"]
        gm.call("admin_verify_player", player_id=pid)
        players[name] = dict(
            player=pid,
            team=player.call("create_team", team_name=name)["id"],
            cookies=cookies(player),
        )
    started = gm.call("admin_start_game", game_id=game)
    if started["hunted_team_id"] != players["Red"]["team"]:
        gm.call("admin_set_hunted", game_id=game, team_id=players["Red"]["team"])

    # Draw Harbour sector around Cairns CBD.
    harbour = [[145.770, -16.920], [145.780, -16.920], [145.780, -16.910], [145.770, -16.910]]

    now = int(time.time())
    with sqlite3.connect(db) as conn:
        conn.execute(
            "INSERT INTO game_sectors(game_id, name, outline_json, layer) VALUES (?, 'Harbour', ?, 1)",
            (game, json.dumps(harbour)),
        )
        claim_code = conn.execute("SELECT claim_code FROM game_sessions WHERE id = ?", (game,)).fetchone()[0]
        # Grant Red a held copy of Voodoo Doll from the started game's cairns-city snapshot.
        voodoo_card = conn.execute(
            "SELECT id FROM game_cards WHERE game_id = ? AND card_key = 'voodoo'", (game,)
        ).fetchone()
        assert voodoo_card is not None, "voodoo card missing from cairns-city snapshot"
        copy_id = conn.execute(
            "SELECT id FROM game_card_copies WHERE game_id = ? AND game_card_id = ? LIMIT 1",
            (game, voodoo_card[0]),
        ).fetchone()[0]
        conn.execute("UPDATE game_card_copies SET location = 'held' WHERE id = ?", (copy_id,))
        conn.execute(
            "INSERT INTO game_card_instances(game_id, copy_id, team_id, acquired_via, acquired_at, vars_json)"
            " VALUES (?, ?, ?, 'shop', ?, '{}')",
            (game, copy_id, players["Red"]["team"], now),
        )
        # Ensure Blue has no mandatory challenge lock so Voodoo Doll is the sole blocker.
        conn.execute("DELETE FROM team_challenge_locks WHERE game_id = ?", (game,))

    print("FIXTURE " + json.dumps(dict(
        url=url,
        game=game,
        claim_code=claim_code,
        admin=cookies(gm),
        red=players["Red"],
        blue=players["Blue"],
    )), flush=True)

    # Support querying the chosen spot from stdin ("SPOT\n") so the browser test
    # can send an exact GPS fix after clicking on the map canvas.
    for line in sys.stdin:
        if line.strip() == "SPOT":
            with sqlite3.connect(db) as conn:
                row = conn.execute(
                    "SELECT i.vars_json FROM game_card_instances i"
                    " JOIN game_card_copies c ON c.id = i.copy_id"
                    " JOIN game_cards d ON d.id = c.game_card_id"
                    " WHERE i.game_id = ? AND d.card_key = 'voodoo' AND i.team_id = ? AND i.closed_at IS NULL"
                    " ORDER BY i.id DESC LIMIT 1",
                    (game, players["Blue"]["team"]),
                ).fetchone()
                spot = json.loads(row[0]).get("spot", "") if row else ""
            print("SPOT " + spot, flush=True)
