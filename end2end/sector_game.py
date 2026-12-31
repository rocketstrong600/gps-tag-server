"""Start a disposable game for Echo's sector map and live map indicators. EOF tears down the server."""

import json
import sqlite3
import sys
import time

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
        player = Session(url, routes).invited(gm, game)
        pid = player.call("create_player", game_id=game, player_name=name,
                          phone_contact=f"040000000{num}", pin="1234")["id"]
        gm.call("admin_verify_player", player_id=pid)
        players[name] = dict(
            player=pid,
            team=player.call("create_team", team_name=name)["id"],
            cookies=cookies(player),
        )
    # Give Red a teammate so the GM can reassign Red off the Hunted team mid-game.
    red2 = Session(url, routes).invited(gm, game)
    red2_id = red2.call("create_player", game_id=game, player_name="Red 2",
                        phone_contact="0400000003", pin="1234")["id"]
    gm.call("admin_verify_player", player_id=red2_id)
    gm.call("admin_assign_player", game_id=game, player_id=red2_id, team_id=players["Red"]["team"])
    started = gm.call("admin_start_game", game_id=game)
    # Put Red in possession of The Box so Red is Hunted and Blue is Hunter.
    if started["hunted_team_id"] != players["Red"]["team"]:
        gm.call("admin_set_hunted", game_id=game, team_id=players["Red"]["team"])
    now = int(time.time())
    # An Echo answer Blue already has, naming a sector the Gamemaster has
    # since removed: the answer keeps the sector as it was, and shows on
    # Blue's map and the Gamemaster's Map tab (never Red's).
    lagoon = [[145.777, -16.9196], [145.779, -16.9196], [145.779, -16.9176], [145.777, -16.9176]]
    decoy_params = json.dumps({
        "type": "decoy",
        "origin": {"lat": -16.9190, "lon": 145.7781, "accuracy_m": 8.0},
        "bearing_deg": 90.0,
        "distance_m": 120.0,
        "speed_mps": 1.4,
    })
    with sqlite3.connect(db) as conn:
        # Blue's Echo intel report.
        conn.execute(
            "INSERT INTO team_intel_reports(game_id, team_id, kind, title, summary, payload_json, created_at)"
            " VALUES (?, ?, 'sector', 'Echo', 'The Box is in Lagoon.', ?, ?)",
            (game, players["Blue"]["team"],
             json.dumps({"sectors": [{"id": 99, "name": "Lagoon", "outline": lagoon}]}), now),
        )
        # Red's active Decoy spoof (Hunted + GM only).
        conn.execute(
            "INSERT INTO timed_effects(game_id, kind, effect_type, label, source_team_id, target_team_id,"
            " duration_secs, remaining_secs, started_at, status, params_json)"
            " VALUES (?, 'powerup', 'box_decoy', 'Decoy', ?, ?, 300, 300, ?, 'active', ?)",
            (game, players["Red"]["team"], players["Red"]["team"], now, decoy_params),
        )
        # Red's Radar hit locating Blue (Hunted + GM only). Reuse a valid card
        # definition from the started game with a 300s temporary map indicator.
        base_def = json.loads(conn.execute(
            "SELECT definition_json FROM game_cards WHERE game_id = ? LIMIT 1", (game,)
        ).fetchone()[0])
        base_def["map_indicator_secs"] = 300
        conn.execute(
            "INSERT INTO game_cards(id, game_id, pack_id, card_key, kind, category, template_key, definition_json, unlimited)"
            " VALUES (900, ?, 'cairns', 'radar-test', 'powerup', 'Hunted', 'powerup', ?, 1)",
            (game, json.dumps(base_def)),
        )
        conn.execute(
            "INSERT INTO game_card_copies(id, game_id, game_card_id, kind, location)"
            " VALUES (900, ?, 900, 'powerup', 'spent')",
            (game,),
        )
        conn.execute(
            "INSERT INTO game_card_instances(id, game_id, copy_id, team_id, acquired_via, acquired_at, closed_at, closed_reason)"
            " VALUES (900, ?, 900, ?, 'incoming', ?, ?, 'completed')",
            (game, players["Blue"]["team"], now, now),
        )
        conn.execute(
            "INSERT INTO submissions(asked_by, id, game_id, team_id, player_id, subject_id, step_id, capture,"
            " lat, lon, accuracy_m, located_at, status, decided_by, decided_at, created_at)"
            " VALUES ('card', 900, ?, ?, ?, 900, 'default', 'gps', -16.922, 145.775, 10.0, ?, 'approved', 'gps', ?, ?)",
            (game, players["Blue"]["team"], players["Blue"]["player"], now, now, now),
        )
        conn.execute(
            "INSERT INTO team_intel_reports(game_id, team_id, card_instance_id, submission_id, kind, title, summary, payload_json, created_at)"
            " VALUES (?, ?, 900, 900, 'shared_evidence', 'Radar', 'Blue reported.', '{}', ?)",
            (game, players["Red"]["team"], now),
        )
    print("FIXTURE " + json.dumps(dict(url=url, game=game, routes=routes, admin=cookies(gm),
                                       red=players["Red"], blue=players["Blue"])), flush=True)
    sys.stdin.read()
