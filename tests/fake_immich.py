#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
#
# The answers of an Immich server to the questions of the preferences, for
# the tour and the screenshots: "good-key" may do everything, "weak-key"
# only read the account, any other key is refused. It listens on a free
# port of this computer and prints its address.
#
# Usage: fake_immich.py

import http.server
import json

PERMISSIONS = {"good-key": ["all"], "weak-key": ["user.read"]}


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

    def answer(self, status, body):
        data = json.dumps(body).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def log_message(self, *_args):
        pass


server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
print(f"http://127.0.0.1:{server.server_port}", flush=True)
server.serve_forever()
