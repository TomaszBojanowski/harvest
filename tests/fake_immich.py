#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
#
# What the app asks of an Immich server, for the tour and the screenshots:
# "good-key" may do everything, "weak-key" only read the account, any other
# key is refused. It remembers the sums of the files it took, nothing else.
# With SECONDS each upload takes that long, and the files NAME are too large.
# It listens on a free port of this computer and prints its address.
#
# Usage: fake_immich.py [SECONDS [NAME...]]

import hashlib
import http.server
import json
import sys
import time

PERMISSIONS = {"good-key": ["all"], "weak-key": ["user.read"]}

taken = {}  # sum: the name of the asset


class Handler(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        key = self.headers.get("x-api-key")
        if self.path == "/api/server/ping":
            self.answer(200, {"res": "pong"})
        elif self.path == "/api/server/version":
            version = {"major": 3, "minor": 4, "patch": 2, "prerelease": None, "featureLevel": 2}
            self.answer(200, version)
        elif key not in PERMISSIONS:
            self.answer(401, {"message": "Invalid API key", "statusCode": 401})
        elif self.path == "/api/api-keys/me":
            self.answer(200, {"id": "1", "permissions": PERMISSIONS[key]})
        elif self.path == "/api/users/me":
            self.answer(200, {"id": "1", "name": "Anna"})
        else:
            self.answer(404, {"message": "Not Found", "statusCode": 404})

    def do_POST(self):
        if self.headers.get("expect"):
            self.send_response_only(100)
            self.end_headers()
        body = self.rfile.read(int(self.headers["content-length"]))
        if "all" not in PERMISSIONS.get(self.headers.get("x-api-key"), []):
            self.answer(401, {"message": "Invalid API key", "statusCode": 401})
        elif self.path == "/api/assets/bulk-upload-check":
            self.answer(200, {"results": [known(f) for f in json.loads(body)["assets"]]})
        elif self.path == "/api/assets":
            boundary = self.headers["content-type"].split("boundary=")[1].encode()
            time.sleep(float(sys.argv[1]) if len(sys.argv) > 1 else 0)
            if any(f'filename="{name}"'.encode() in body for name in sys.argv[2:]):
                self.answer(413, {"message": "Payload Too Large", "statusCode": 413})
                return
            part = body.split(b"--" + boundary)[-2]
            file = part.split(b"\r\n\r\n", 1)[1][:-2]
            sha1 = hashlib.sha1(file).hexdigest()
            status = "duplicate" if sha1 in taken else "created"
            asset = taken.setdefault(sha1, f"asset-{len(taken) + 1}")
            self.answer(200 if status == "duplicate" else 201, {"id": asset, "status": status})
        else:
            self.answer(404, {"message": "Not Found", "statusCode": 404})

    def answer(self, status, body):
        data = json.dumps(body).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def log_message(self, *_args):
        pass


def known(file):
    if file["checksum"] not in taken:
        return {"id": file["id"], "action": "accept"}
    there = {"action": "reject", "reason": "duplicate", "isTrashed": False}
    return {"id": file["id"], "assetId": taken[file["checksum"]], **there}


server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
print(f"http://127.0.0.1:{server.server_port}", flush=True)
server.serve_forever()
