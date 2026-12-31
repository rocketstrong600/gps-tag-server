"""Start a disposable game where Red and Green hunt with curses and Blue holds
The Box. Lines on stdin: `play <team> <card> <target team> [<challenge>]` has a
team play a curse, handing over a challenge if it asks for one, `grant <team>
<card>` and `take <team> <card>` have the Gamemaster give a card or take it
away, `end <card>` has the Gamemaster end one, `box <team>` hands The Box over,
`owe <team>` takes away the team's mandatory challenge so it has to choose from
the rest, `pick <team> <card>` locks one in and `finish <team> <card>` approves
one,
`pause` and `resume` hold the game, and `leave <secs>` cuts a paused game's
clocks to that long; each is answered with `DONE`. EOF tears down the server.

The first challenge a team has to do is dealt at random, so the fixture's
`spare` lists photo challenges nobody holds, as `[<card>, <title>]`."""

import json
import shutil
import sqlite3
import sys

from live_game import ROOT, Session, client_routes, server
from media_upload import send


def cookies(session):
    return [{"name": c.name, "value": c.value, "url": session.base} for c in session.cookies]


HELD = {"Red": ("dont-move", "not-it"), "Green": ("fragile-box", "take-this"), "Blue": ("stranded",)}

with server() as (url, password, db):
    routes = client_routes()
    shutil.copytree(ROOT / "packs/cairns-city", db.parent / "packs/cairns-city")
    gm = Session(url, routes)
    gm.call("admin_login", password=password)
    game = gm.call("create_game", game_name="Channel test", team_alloc_rule="user")["id"]
    gm.call("set_active_game", game_id=game)
    gm.call("admin_toggle_game_pack", game_id=game, pack_id="cairns-city", enabled="true")
    # Set here, so balancing the pack doesn't change what the tests wait for.
    for key, cooldown in (("box_movement", 180), ("disruption", 90), ("task_prompt", 120)):
        gm.call("admin_save_game_channel_override", game_id=game, channel_key=key, applies_to="all",
                max_active=1, cooldown_secs=cooldown)
    teams = {}
    for num, name in enumerate(("Red", "Blue", "Green"), 1):
        player = Session(url, routes).invited(gm, game)
        pid = player.call("create_player", game_id=game, player_name=name,
                          phone_contact=f"040000000{num}", pin="1234")["id"]
        gm.call("admin_verify_player", player_id=pid)
        teams[name] = dict(team=player.call("create_team", team_name=name)["id"], session=player)
    with sqlite3.connect(db) as conn:
        conn.execute("UPDATE game_card_types SET starting = 0 WHERE kind = 'challenge'")
        conn.execute("UPDATE game_card_types SET hand_limit = 9 WHERE kind = 'curse'")
    blue = teams["Blue"]["team"]
    # Red sees Blue's small team photo in both the scoreboard and target picker.
    player = teams["Blue"]["session"]
    version = player.call("get_lobby_roster")["photo"]["version"]
    assert send(player, "PUT", f"/api/team-photo/{game}/{blue}/{version}",
                (ROOT / "end2end/photo.jpg").read_bytes(), {"Content-Type": "image/jpeg"})[0] == 204
    # Whoever starts with it, Red and Green end up owing a challenge.
    if gm.call("admin_start_game", game_id=game)["hunted_team_id"] == blue:
        gm.call("admin_set_hunted", game_id=game, team_id=teams["Red"]["team"])
    gm.call("admin_set_hunted", game_id=game, team_id=blue)
    cards = {row["card"]["id"]: row for row in gm.call("admin_list_game_cards", game_id=game)
             if row["pack_id"] == "cairns-city"}
    for name, keys in HELD.items():
        for key in keys:
            gm.call("admin_grant_card", game_id=game, team_id=teams[name]["team"],
                    game_card_id=cards[key]["game_card_id"])
    with sqlite3.connect(db) as conn:
        spare = conn.execute(
            "SELECT d.card_key, json_extract(d.definition_json, '$.title') FROM game_cards d"
            " WHERE d.kind = 'challenge' AND json_extract(d.definition_json, '$.verify.capture') = 'photo'"
            " AND json_array_length(d.definition_json, '$.checkpoints') IS NULL"
            " AND NOT EXISTS (SELECT 1 FROM game_card_copies c WHERE c.game_card_id = d.id AND c.location <> 'deck')"
            " ORDER BY d.id").fetchall()
    print("FIXTURE " + json.dumps(dict(url=url, game=game, routes=routes, admin=dict(cookies=cookies(gm)), spare=spare,
                                       **{name.lower(): dict(team=t["team"], cookies=cookies(t["session"]))
                                          for name, t in teams.items()})), flush=True)

    def held(team, *keys):
        """The instances of `keys` in the team's hand."""
        hand = {c["face"]["card"]["title"]: c["instance_id"]
                for c in teams[team]["session"].call("get_team_table")["cards"]}
        return [hand[cards[key]["card"]["title"]] for key in keys]

    for line in sys.stdin:
        verb, *rest = line.split()
        if verb == "play":
            name, key, target, *passed = rest
            instance, *passed = held(name, key, *passed)
            teams[name]["session"].call("play_card", as_json=True, req=dict(
                instance_id=instance, target_team_id=teams[target]["team"],
                inputs={"challenge": str(i) for i in passed}, fix=None))
        elif verb == "grant":
            card = cards[rest[1]]["game_card_id"]
            # A card taken from another team is in the discard pile. The only copy
            # may also have been dealt as somebody's first challenge.
            with sqlite3.connect(db) as conn:
                conn.execute("UPDATE game_card_copies SET location = 'deck' WHERE location = 'discard'")
                conn.execute("INSERT INTO game_card_copies(game_id, game_card_id, kind, location)"
                             " SELECT game_id, id, kind, 'deck' FROM game_cards WHERE id = ? AND NOT EXISTS"
                             " (SELECT 1 FROM game_card_copies WHERE game_card_id = ? AND location = 'deck')", (card, card))
            gm.call("admin_grant_card", game_id=game, team_id=teams[rest[0]]["team"], game_card_id=card)
        elif verb == "take":
            gm.call("admin_remove_card", game_id=game, team_id=teams[rest[0]]["team"],
                    instance_id=held(*rest)[0])
        elif verb == "box":
            gm.call("admin_set_hunted", game_id=game, team_id=teams[rest[0]]["team"])
        elif verb == "owe":
            team = teams[rest[0]]
            lock = team["session"].call("get_team_table")["claim_lock"]
            gm.call("admin_remove_card", game_id=game, team_id=team["team"], instance_id=lock["instance_id"])
        elif verb == "pick":
            session = teams[rest[0]]["session"]
            lock = session.call("get_team_table")["claim_lock"]
            session.call("pick_mandatory_card", instance_id=held(*rest)[0], lock_id=lock["id"])
        elif verb == "finish":
            gm.call("admin_approve_card", game_id=game, team_id=teams[rest[0]]["team"],
                    instance_id=held(*rest)[0])
        elif verb == "end":
            with sqlite3.connect(db) as conn:
                effect, = conn.execute(
                    "SELECT e.id FROM timed_effects e JOIN game_card_instances i ON i.id = e.card_instance_id"
                    " JOIN game_card_copies c ON c.id = i.copy_id JOIN game_cards d ON d.id = c.game_card_id"
                    " WHERE e.status = 'active' AND d.card_key = ?", (rest[0],)).fetchone()
            gm.call("admin_end_timed_effect", game_id=game, effect_id=effect, status="cancelled")
        elif verb == "leave":
            with sqlite3.connect(db) as conn:
                conn.execute("UPDATE timed_effects SET remaining_secs = min(remaining_secs, ?)"
                             " WHERE status = 'active'", (int(rest[0]),))
        else:
            gm.call(f"admin_{verb}_game", game_id=game)
        print("DONE", flush=True)
