"""Run after cargo leptos build with python3 end2end/media_upload.py.

The evidence upload over real HTTP: the multipart form, the type and size
checks, and playback with range requests, against a throwaway local server.
"""

import json
import re
import secrets
import shutil
import sqlite3
import time
from urllib import error, request

from live_game import BINARY, ROOT, Session, card_step, client_routes, server

JPEG = b"\xff\xd8\xff\xe0" + secrets.token_bytes(40_000)
PNG = b"\x89PNG\r\n\x1a\n" + secrets.token_bytes(1_000)
META = json.dumps({"width": 1600, "height": 1200})


def routes():
    # The browser doesn't call the capture functions until the camera lands, so
    # its build may leave them out. The server binary always has them.
    found = client_routes()
    for match in re.finditer(rb"/api/(open_capture|submit_answer)[0-9]{5,20}", BINARY.read_bytes()):
        found.setdefault(match[1].decode(), match[0].decode())
    return found


def form(fields, file=None):
    boundary = secrets.token_hex(12)
    body = b""
    for name, value in fields:
        body += f'--{boundary}\r\nContent-Disposition: form-data; name="{name}"\r\n\r\n{value}\r\n'.encode()
    if file:
        mime, data = file
        body += (f'--{boundary}\r\nContent-Disposition: form-data; name="file"; filename="evidence"\r\n'
                 f"Content-Type: {mime}\r\n\r\n").encode() + data + b"\r\n"
    body += f"--{boundary}--\r\n".encode()
    return body, f"multipart/form-data; boundary={boundary}"


def send(session, method, path, body=None, headers=None):
    req = request.Request(session.base + path, body, headers or {}, method=method)
    try:
        with session.client.open(req, timeout=30) as response:
            return response.status, response.headers, response.read()
    except error.HTTPError as exc:
        return exc.code, exc.headers, exc.read()


def upload(session, token, file, meta=META):
    body, kind = form([("token", token), ("meta", meta)], file)
    return send(session, "POST", "/api/upload", body, {"Content-Type": kind})


def exercise(url, password, database):
    names = routes()
    gm, red, blue, stranger = (Session(url, names) for _ in range(4))
    gm.call("admin_login", password=password)
    game = gm.call("create_game", game_name="Upload test", team_alloc_rule="user", tag_immunity_secs=0)["id"]
    gm.call("set_active_game", game_id=game)
    gm.call("admin_toggle_game_pack", game_id=game, pack_id="cairns-city", enabled="true")
    teams = []
    for num, (player, name) in enumerate([(red, "Red"), (blue, "Blue")], 1):
        player.invited(gm, game)
        pid = player.call("create_player", game_id=game, player_name=name,
                          phone_contact=f"040000000{num}", pin="1234")["id"]
        gm.call("admin_verify_player", player_id=pid)
        teams.append(player.call("create_team", team_name=name)["id"])
    # Everyone playing can see a team, and nobody else. No submission is created.
    def photo_path():
        photo = red.call("get_lobby_roster")["photo"]
        return f"/api/team-photo/{game}/{teams[0]}/{photo['version']}"

    portrait = (ROOT / "end2end/photo.jpg").read_bytes()
    path = photo_path()
    headers = {"Content-Type": "image/jpeg"}
    assert send(stranger, "PUT", path, portrait, headers)[0] == 401
    assert send(blue, "PUT", path, portrait, headers)[0] == 409
    assert send(red, "PUT", path, PNG, headers)[0] == 415
    assert send(red, "PUT", path, JPEG, headers)[0] == 400  # valid magic but not a decodable image
    assert send(red, "PUT", path, portrait, headers)[0] == 204
    assert send(red, "PUT", path, portrait, headers)[0] == 409  # another phone's stale take
    path = photo_path()
    for size in ["", "/small"]:
        assert send(stranger, "GET", path + size)[0] == 404
    for viewer in [gm, red, blue]:
        status, response, image = send(viewer, "GET", path)
        assert status == 200 and response["Cache-Control"].startswith("private,") and image == portrait
    assert send(red, "PUT", path, portrait + b"new", headers)[0] == 204
    assert send(gm, "GET", path)[0] == 404
    path = photo_path()
    with sqlite3.connect(database) as db:
        assert not db.execute("SELECT 1 FROM submissions").fetchone()
    photos = {str(teams[0]): int(path.split("/")[-1])}
    assert blue.call("get_team_photos", game_id=game) == photos
    # The pack has one copy of the card under test, so deal nothing at the start.
    with sqlite3.connect(database) as db:
        db.execute("UPDATE game_card_types SET starting = 0 WHERE kind = 'challenge'")
    gm.call("admin_start_game", game_id=game)
    assert send(red, "PUT", path, portrait, headers)[0] == 409
    assert send(gm, "GET", path)[2] == portrait + b"new"
    assert blue.call("get_team_photos", game_id=game) == photos
    preview = send(blue, "GET", path + "/small")[2]
    assert preview.startswith(b"\xff\xd8") and preview != portrait and not preview.endswith(b"new")
    stranger.call("get_team_photos", game_id=game, reject="Unauthorized")
    blue.call("get_team_photos", game_id=game + 1, reject="Unauthorized")
    print("Players see each other's team photos, and strangers don't")
    team = teams[0]
    card = next(row for row in gm.call("admin_list_game_cards", game_id=game) if row["card"]["id"] == "rainbows")
    gm.call("admin_grant_card", game_id=game, team_id=team, game_card_id=card["game_card_id"])
    hand = red.call("get_team_table")["cards"]
    instance = next(c["instance_id"] for c in hand if c["face"]["card"]["title"] == "Rainbows")

    ticket = red.call("open_capture", as_json=True, subject=card_step(instance, "red"))
    assert ticket["profile"]["kind"] == "photo" and ticket["profile"]["max_edge"] == 1600, ticket
    blue.call("open_capture", as_json=True, subject=card_step(instance, "red"), reject="Card not found")
    red.call("open_capture", as_json=True, subject=card_step(instance, "orange"), reject="earlier checkpoint")
    token = ticket["token"]
    print("Capture token issued")

    # Refusals before anything is stored leave the token unspent.
    status, _, body = upload(stranger, token, ("image/jpeg", JPEG))
    assert status == 401, (status, body)
    status, _, body = upload(blue, token, ("image/jpeg", JPEG))
    assert status == 403, (status, body)
    status, _, body = upload(red, token, ("image/jpeg", PNG))
    assert status == 415, (status, body)
    status, _, body = upload(red, token, ("video/mp4", JPEG))
    assert status == 415, (status, body)
    status, _, body = upload(red, token, ("image/jpeg", b"\xff\xd8\xff" + bytes(6_000_001)))
    assert status == 413, (status, body)
    status, _, body = upload(red, token, ("image/jpeg", JPEG), meta='{"width": 0}')
    assert status == 409 and b"size is out of range" in body, (status, body)
    status, _, body = upload(red, token, None)
    assert status == 400, (status, body)
    uploads = database.parent / "uploads" / str(game)
    assert not list(uploads.glob("*")), list(uploads.glob("*"))
    print("Unsigned, foreign, mistyped, oversized and incomplete uploads refused, nothing stored")

    status, _, body = upload(red, token, ("image/jpeg; codecs=x", JPEG))
    assert status == 200, (status, body)
    submission = json.loads(body)["submission_id"]
    stored = list(uploads.glob("*"))
    assert len(stored) == 1 and stored[0].suffix == ".jpg" and stored[0].read_bytes() == JPEG, stored
    status, _, body = upload(red, token, ("image/jpeg", JPEG))
    assert status == 410 and b"expired" in body, (status, body)
    red.call("open_capture", as_json=True, subject=card_step(instance, "red"), reject="already waiting")
    print("Photo stored and queued; the token is spent")

    # This server has no Decision Model key, so the worker hands it to the Gamemaster.
    with sqlite3.connect(f"file:{database}?mode=ro", uri=True) as db:
        for _ in range(50):
            row = db.execute("SELECT status, last_error FROM submissions WHERE id = ?", (submission,)).fetchone()
            if row[0] != "pending":
                break
            time.sleep(0.1)
    assert row == ("needs_review", "No Decision Model is configured"), row
    print("The worker sent it to the Gamemaster's queue")

    media = f"/api/media/{submission}"
    status, headers, body = send(red, "GET", media)
    assert status == 200 and body == JPEG, status
    assert headers["Content-Type"] == "image/jpeg", headers
    assert headers["Cache-Control"] == "private, no-store", headers
    assert headers["X-Content-Type-Options"] == "nosniff", headers
    status, headers, body = send(red, "GET", media, headers={"Range": "bytes=4-13"})
    assert status == 206 and body == JPEG[4:14], (status, len(body))
    assert headers["Content-Range"] == f"bytes 4-13/{len(JPEG)}", headers
    assert send(gm, "GET", media)[0] == 200
    for viewer in (blue, stranger):
        assert send(viewer, "GET", media)[0] == 404
    assert send(red, "GET", "/api/media/999")[0] == 404
    print("Playback for the team and the Gamemaster, with ranges; 404 for everyone else")

    spectator = Session(url, names)
    code = gm.call("get_admin_game", id=game)["Authorized"]["spectator_code"]
    spectator.call("spectator_join", code=code)
    assert "photo" not in spectator.call("get_spectator_roster", game_id=game)
    spectator.call("get_team_photos", game_id=game, reject="Unauthorized")
    for size in ["", "/small"]:
        assert send(spectator, "GET", path + size)[0] == 404
    gm.call("admin_complete_game", game_id=game)
    public = stranger.call("get_scoreboard", game_id=game, viewer_mode="player")
    assert public["status"] == "completed"
    stranger.call("get_team_photos", game_id=game, reject="Unauthorized")
    assert blue.call("get_team_photos", game_id=game) == photos
    print("Spectators and public results get neither size of the team photo")


if __name__ == "__main__":
    if not BINARY.exists():
        raise SystemExit("Run cargo leptos build first")
    with server() as (url, password, database):
        shutil.copytree(ROOT / "packs/cairns-city", database.parent / "packs/cairns-city")
        exercise(url, password, database)
    print("Media upload test passed")
