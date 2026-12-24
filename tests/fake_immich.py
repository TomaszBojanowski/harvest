#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
#
# What the app asks of an Immich server, for the tour and the screenshots:
# "good-key" may do everything, "weak-key" only read the account, "plain-key"
# also upload, but fill no album and make no stack, any other key is
# refused. It remembers the sums and the names of the files it took, its
# albums and its stacks, nothing else; an address with a path, as in
# …/other, has files of its own, and one as in …/slow takes its time over
# each file, one as in …/slower more than twice that; it takes several files
# at once. One as in …/v4 is an Immich 4.0.1, the others are 3.4.2. One as in
# …/revoked refuses "good-key" from the third upload on, as after that key was
# deleted, and takes another key. One as in …/loses has lost a file, once,
# when it is asked about files it has all of, as before a deletion from a
# card.
# With SECONDS each upload takes that long, read at a steady pace, so that
# the app sees the bytes of a file go as from a slower server, and the
# files NAME are too large.
# It listens on PORT of this computer, or on a free one, and prints its
# address.
#
# Usage: fake_immich.py [--port PORT] [SECONDS [NAME...]]

import hashlib
import http.server
import json
import re
import sys
import time
import urllib.parse

PERMISSIONS = {
    "good-key": ["all"],
    "weak-key": ["user.read"],
    "plain-key": ["user.read", "asset.upload"],
}

accounts = {}  # path: {sum: the name of the asset}
names = {}  # (path, the name of the asset): the name of its file
albums = {}  # path: [album]
stacks = {}  # path: [stack], the file on top first in its assets
uploads = {}  # path: the uploads asked for
lost = set()  # the paths that lost a file

args = sys.argv[1:]
port = 0
if args[:1] == ["--port"]:
    port = int(args[1])
    args = args[2:]


class Handler(http.server.BaseHTTPRequestHandler):
    def route(self):
        """The path of the API, and the files of the account."""
        account, _, path = self.path.partition("/api/")
        self.account = account
        self.albums = albums.setdefault(account, [])
        return f"/api/{path}", accounts.setdefault(account, {})

    def revoked(self):
        """The key of a …/revoked account after two uploads."""
        return (
            "/revoked" in self.account
            and uploads.get(self.account, 0) >= 2
            and self.headers.get("x-api-key") == "good-key"
        )

    def may(self, permission):
        """Whether the key has the permission; otherwise the refusal."""
        has = PERMISSIONS.get(self.headers.get("x-api-key"))
        if has is None or self.revoked():
            self.answer(401, {"message": "Invalid API key", "statusCode": 401})
            return False
        if "all" in has or permission in has:
            return True
        message = f"Missing required permission: {permission}"
        self.answer(403, {"message": message, "statusCode": 403})
        return False

    def do_GET(self):
        key = self.headers.get("x-api-key")
        path, _ = self.route()
        if path == "/api/server/ping":
            self.answer(200, {"res": "pong"})
        elif path == "/api/server/version":
            major, minor, patch = (4, 0, 1) if "/v4" in self.account else (3, 4, 2)
            version = {"major": major, "minor": minor, "patch": patch}
            self.answer(200, {**version, "prerelease": None, "featureLevel": 2})
        elif key not in PERMISSIONS or self.revoked():
            self.answer(401, {"message": "Invalid API key", "statusCode": 401})
        elif path == "/api/api-keys/me":
            self.answer(200, {"id": "1", "permissions": PERMISSIONS[key]})
        elif path == "/api/users/me":
            self.answer(200, {"id": "1", "name": "Anna"})
        elif path.startswith("/api/albums?"):
            if self.may("album.read"):
                asked = urllib.parse.parse_qs(path.partition("?")[2])
                self.answer(200, [a for a in self.albums if a["albumName"] in asked["name"]])
        elif path == "/api/stacks":
            if self.may("stack.read"):
                self.answer(200, stacks.get(self.account, []))
        else:
            self.answer(404, {"message": "Not Found", "statusCode": 404})

    def do_PUT(self):
        ids = json.loads(self.rfile.read(int(self.headers["content-length"])))["ids"]
        self.route()
        if self.may("albumAsset.create"):
            self.answer(200, [{"id": asset, "success": True} for asset in ids])

    def do_POST(self):
        if self.headers.get("expect"):
            self.send_response_only(100)
            self.end_headers()
        length = int(self.headers["content-length"])
        seconds = 0.6 if "/slow" in self.path else float(args[0] if args else 0)
        if "/slower" in self.path:
            seconds = 1.5
        if self.path.split("?")[0].endswith("/api/assets") and seconds > 0:
            body = b""
            for part in range(20):
                body += self.rfile.read(length * (part + 1) // 20 - len(body))
                time.sleep(seconds / 20)
        else:
            body = self.rfile.read(length)
        if len(body) < length:  # broken off by the app
            return
        path, taken = self.route()
        if path == "/api/albums":
            if self.may("album.create"):
                name = json.loads(body)["albumName"]
                album = {"id": f"album-{len(self.albums) + 1}", "albumName": name}
                self.albums.append({**album, "createdAt": "2026-11-30T12:00:00.000Z"})
                self.answer(201, self.albums[-1])
        elif path == "/api/stacks":
            if self.may("stack.create"):
                self.stack(json.loads(body)["assetIds"], taken)
        elif not self.may("asset.upload"):
            pass
        elif path == "/api/assets/bulk-upload-check":
            asked = [f["checksum"] for f in json.loads(body)["assets"]]
            if "/loses" in self.account and self.account not in lost and taken.keys() >= set(asked):
                lost.add(self.account)
                del taken[asked[0]]
            results = [known(taken, f) for f in json.loads(body)["assets"]]
            self.answer(200, {"results": results})
        elif path == "/api/assets":
            uploads[self.account] = uploads.get(self.account, 0) + 1
            boundary = self.headers["content-type"].split("boundary=")[1].encode()
            if any(f'filename="{name}"'.encode() in body for name in args[1:]):
                self.answer(413, {"message": "Payload Too Large", "statusCode": 413})
                return
            part = body.split(b"--" + boundary)[-2]
            file = part.split(b"\r\n\r\n", 1)[1][:-2]
            sha1 = hashlib.sha1(file).hexdigest()
            status = "duplicate" if sha1 in taken else "created"
            asset = taken.setdefault(sha1, f"asset-{len(taken) + 1}")
            name = re.search(rb'name="filename"\r\n\r\n(.*?)\r\n', body)
            names[self.account, asset] = name[1].decode() if name else ""
            self.answer(200 if status == "duplicate" else 201, {"id": asset, "status": status})
        else:
            self.answer(404, {"message": "Not Found", "statusCode": 404})

    def stack(self, ids, taken):
        """A stack of these files, the first on top."""
        if len(ids) < 2 or not set(ids) <= set(taken.values()):
            message = "Not found or no asset.update access"
            self.answer(400, {"message": message, "statusCode": 400})
            return
        of_account = stacks.setdefault(self.account, [])
        assets = [{"id": i, "originalFileName": names[self.account, i]} for i in ids]
        stack = {"id": f"stack-{len(of_account) + 1}", "primaryAssetId": ids[0], "assets": assets}
        of_account.append(stack)
        self.answer(201, stack)

    def answer(self, status, body):
        data = json.dumps(body).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def log_message(self, *_args):
        pass


def known(taken, file):
    if file["checksum"] not in taken:
        return {"id": file["id"], "action": "accept"}
    there = {"action": "reject", "reason": "duplicate", "isTrashed": False}
    return {"id": file["id"], "assetId": taken[file["checksum"]], **there}


server = http.server.ThreadingHTTPServer(("127.0.0.1", port), Handler)
print(f"http://127.0.0.1:{server.server_port}", flush=True)
server.serve_forever()
