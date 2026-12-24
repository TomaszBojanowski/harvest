#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
#
# The questions build-aux/proba-immich.sh asks the Immich server, with the
# key from the standard input. The files are those the database of the trial
# says the app uploaded as new; no other file of the account is asked about,
# and nothing it prints or writes has the key or the address in it.
#
#   proba-immich.py adres WPISANY
#       the address as the other commands need it: without /api, and with
#       http:// when it has no scheme
#   proba-immich.py uprawnienia ADRES
#       whether the server answers and the key has what the trial needs
#   proba-immich.py log ADRES LOG WYNIK
#       the log of the app without the key and the address
#   proba-immich.py ocen ADRES DOM LOG WYNIK
#       the table of the points, WYNIK.md: what the app says of the points
#       1 to 3, and what the server says of its files
#   proba-immich.py wyslane ADRES DOM
#       the files of the trial on the account, counted for the question about
#       them; nothing when there are none
#   proba-immich.py usun ADRES DOM
#       deletes them for good, each only with the sum of its copy
import base64
import glob
import json
import os
import sqlite3
import sys
import time
import urllib.error
import urllib.request
import xml.etree.ElementTree as ElementTree

NEEDS = ["asset.upload", "stack.create", "asset.read", "asset.delete"]
TITLES = {"1": "Połączenie i uprawnienia", "2": "Import z karty", "3": "Wysyłka",
          "4": "Opis z .xmp", "5": "Słowo kluczowe z .xmp",
          "6": "Stos RAW+JPG z JPG na wierzchu", "7": "Zdjęcia bez pary poza stosem"}
# The server reads the metadata after it has answered the upload.
PATIENCE = 180
WORKS, FAILS = "DZIAŁA", "NIE DZIAŁA"
DC = "{http://purl.org/dc/elements/1.1/}"
LI = "{http://www.w3.org/1999/02/22-rdf-syntax-ns#}li"


class Refused(Exception):
    """The server said no, with this status."""

    def __init__(self, status, message):
        super().__init__(f"{status} {message}")
        self.status = status


class NoRedirect(urllib.request.HTTPRedirectHandler):
    """The key goes to no other address."""

    def redirect_request(self, *_args):
        return None


class Server:
    def __init__(self, address, key):
        self.address, self.key = address, key
        self.opener = urllib.request.build_opener(NoRedirect, urllib.request.ProxyHandler({}))

    def ask(self, method, path, body=None, with_key=True):
        data = None if body is None else json.dumps(body).encode()
        request = urllib.request.Request(f"{self.address}/api{path}", data=data, method=method)
        if with_key:
            request.add_header("x-api-key", self.key)
        request.add_header("Accept", "application/json")
        request.add_header("User-Agent", "Harvest-trial")
        if data is not None:
            request.add_header("Content-Type", "application/json")
        try:
            with self.opener.open(request, timeout=30) as answer:
                text = answer.read()
        except urllib.error.HTTPError as error:
            try:
                message = json.loads(error.read()).get("message", "")
            except (ValueError, AttributeError):
                message = ""
            raise Refused(error.code, message) from None
        return json.loads(text) if text else None


def uploaded(home):
    """The files of the trial that the server took as new, and how many it
    had before."""
    # The Flatpak keeps it in .var, a hidden folder.
    found = glob.glob(f"{home}/**/harvest.sqlite3", recursive=True, include_hidden=True)
    if not found:
        return [], 0
    database = sqlite3.connect(found[0])
    try:
        rows = database.execute(
            "SELECT f.shot, f.source_path, i.destination || '/' || f.target_path, f.sha1,"
            " u.asset_id, u.already FROM uploads u JOIN files f ON f.id = u.file_id"
            " JOIN imports i ON i.id = f.import_id WHERE u.state = 'done' ORDER BY f.id"
        ).fetchall()
    finally:
        database.close()
    files = [dict(zip(("shot", "source", "copy", "sha1", "id", "already"), row)) for row in rows]
    return [f for f in files if not f["already"]], sum(1 for f in files if f["already"])


def completed(typed):
    """The address of the server, from what the author typed."""
    address = typed.strip().rstrip("/").removesuffix("/api").rstrip("/")
    return f"http://{address}" if address and "://" not in address else address


def counted(number, one="plik", few="pliki", many="plików"):
    """The number with the form of the word that Polish has for it."""
    if number == 1:
        return f"{number} {one}"
    is_few = number % 10 in (2, 3, 4) and number % 100 not in (12, 13, 14)
    return f"{number} {few if is_few else many}"


def of_all(files):
    """“4 z 4 plików”: the word goes with the second number."""
    return f"{len(files)} z {len(files)} {'pliku' if len(files) == 1 else 'plików'}"


def name(file):
    return os.path.basename(file["source"])


def is_raw(file):
    return not file["source"].lower().endswith((".jpg", ".jpeg", ".heic", ".hif", ".png"))


def sidecar(file):
    """The description and the keywords of the sidecar next to the copy."""
    try:
        tree = ElementTree.parse(file["copy"] + ".xmp")
    except (OSError, ElementTree.ParseError):
        return None, []
    items = {tag: [li.text for part in tree.iter(DC + tag) for li in part.iter(LI)]
             for tag in ("description", "subject")}
    return (items["description"] or [None])[0], items["subject"]


def told(asset):
    """What the server says of a file: its description and its tags."""
    description = (asset.get("exifInfo") or {}).get("description") or ""
    return description, {tag.get("name") for tag in asset.get("tags") or []}


def permissions(server):
    try:
        # Public: told before the key is tried, and asked without it.
        version = server.ask("GET", "/server/version", with_key=False)
        print("Serwer: Immich {major}.{minor}.{patch}".format(**version))
        has = server.ask("GET", "/api-keys/me")["permissions"]
    except Refused as error:
        if error.status == 401:
            print("Serwer nie przyjmuje tego klucza.")
        else:
            print(f"Serwer odmawia: {error}")
        return 3
    except (OSError, ValueError, KeyError, TypeError) as error:
        why = str(getattr(error, "reason", "")) or type(error).__name__
        print(f"Pod tym adresem nie odpowiada serwer Immich: {why}")
        return 3
    missing = [p for p in NEEDS if p not in has and "all" not in has]
    if missing:
        print(f"Kluczowi brakuje uprawnień: {', '.join(missing)}")
        return 3
    if "user.read" in has or "all" in has:
        print(f"Konto: {server.ask('GET', '/users/me').get('name', '?')}")
    return 0


def of_app(log):
    """What the app says of its points."""
    results = {}
    with open(log, errors="replace") as file:
        for line in file:
            if line.startswith("harvest: trial: result\t"):
                _, number, state, why = line.rstrip("\n").split("\t", 3)
                results[number] = (WORKS if state == WORKS else FAILS, why)
    return results


def read_by_server(server, files):
    """What the server says of each file, once it has read the metadata of
    them all or the patience is over."""
    until = time.monotonic() + PATIENCE
    expected = {f["id"]: sidecar(f) for f in files}
    while True:
        assets = {f["id"]: server.ask("GET", f"/assets/{f['id']}") for f in files}
        ready = all(told(assets[i])[0] == (text or "") and set(words) <= told(assets[i])[1]
                    for i, (text, words) in expected.items())
        if ready or time.monotonic() > until:
            return assets, expected
        time.sleep(2)


def judge(server, home, log, out):
    results = of_app(log)
    for number in "123":
        results.setdefault(number, (FAILS, "program do tego nie doszedł"))
    files, before = uploaded(home)
    if not files:
        why = "żaden plik nie został wysłany jako nowy"
        if before:
            why = (f"już na koncie z tej próby: {counted(before)}; usuń z konta, także z kosza, "
                   "to, co wysłała, i uruchom ją jeszcze raz")
        results.update({number: (FAILS, why) for number in "4567"})
    else:
        try:
            results.update(of_server(server, files, before))
        except (Refused, OSError, ValueError) as error:
            why = f"serwer nie odpowiedział na pytanie o pliki: {error}"
            results.update({number: (FAILS, why) for number in "4567"})
    lines = ["| Punkt | Wynik | Szczegóły |", "|---|---|---|"]
    for number, title in TITLES.items():
        state, why = results[number]
        why = clean(server, why)
        print(f"  {number}  {title:<32} {state:<11} {why}")
        lines.append(f"| {number}. {title} | {state} | {why.replace('|', '/')} |")
    with open(out + ".md", "w") as file:
        file.write("\n".join(lines) + "\n")
    return 0 if all(state == WORKS for state, _ in results.values()) else 1


def of_server(server, files, before):
    """The points 4 to 7."""
    assets, expected = read_by_server(server, files)
    results = {}

    def point(number, wrong, right):
        results[number] = (FAILS, "; ".join(wrong)) if wrong else (WORKS, right)

    wrong = [f"{name(f)}: „{told(assets[f['id']])[0]}” zamiast „{expected[f['id']][0]}”"
             for f in files if not expected[f["id"]][0]
             or told(assets[f["id"]])[0] != expected[f["id"]][0]]
    point("4", wrong, f"„{expected[files[0]['id']][0]}” przy {of_all(files)}")
    wrong = [f"{name(f)}: {sorted(map(str, told(assets[f['id']])[1]))}" for f in files
             if not expected[f["id"]][1]
             or not set(expected[f["id"]][1]) <= told(assets[f["id"]])[1]]
    words = ", ".join(expected[files[0]["id"]][1])
    point("5", wrong, f"„{words}” przy {of_all(files)}")

    shots = {}
    for file in files:
        shots.setdefault(file["shot"], []).append(file)
    pairs = [sorted(shot, key=is_raw) for shot in shots.values() if len(shot) == 2]
    stack = {f["id"]: assets[f["id"]].get("stack") or {} for f in files}
    if not pairs:
        why = "żadna para nie została wysłana jako nowa"
        point("6", [why + (f"; już na koncie: {counted(before)}" if before else
                           ": na karcie nie ma pary RAW+JPG albo wysyłka jest niepełna")], "")
    else:
        wrong = []
        for photo, raw in pairs:
            ours, other = stack[photo["id"]], stack[raw["id"]]
            if not ours.get("id") or ours.get("id") != other.get("id"):
                wrong.append(f"{name(photo)} i {name(raw)} nie są w jednym stosie")
            elif ours.get("primaryAssetId") != photo["id"]:
                wrong.append(f"na wierzchu nie jest {name(photo)}")
            elif ours.get("assetCount", 2) != 2:
                wrong.append(f"w stosie: {counted(ours['assetCount'])}")
        point("6", wrong, "; ".join(f"{name(p)} na wierzchu, pod nim {name(r)}" for p, r in pairs))
    alone = [shot[0] for shot in shots.values() if len(shot) == 1]
    wrong = [f"{name(f)} jest w stosie" for f in alone if stack[f["id"]].get("id")]
    if not alone:
        wrong = ["żadne zdjęcie bez pary nie zostało wysłane jako nowe"]
    point("7", wrong, ", ".join(name(f) for f in alone))
    return results


def delete(server, home):
    files, _ = uploaded(home)
    ours, left = [], []
    for file in files:
        sum_there = server.ask("GET", f"/assets/{file['id']}").get("checksum", "")
        same = sum_there == base64.b64encode(bytes.fromhex(file["sha1"])).decode()
        (ours if same else left).append(file)
    if ours:
        server.ask("DELETE", "/assets", {"ids": [f["id"] for f in ours], "force": True})
    until = time.monotonic() + 60
    there = ours
    while there and time.monotonic() < until:
        there = [f for f in there if is_there(server, f)]
        if there:
            time.sleep(1)
    print(f"Usunięte z konta testowego: {len(ours) - len(there)} z {len(files)}.")
    for file in left:
        print(f"  {name(file)} zostaje: suma na serwerze jest inna niż kopii.")
    for file in there:
        print(f"  {name(file)} jest nadal na serwerze.")
    return 1 if left or there else 0


def is_there(server, file):
    try:
        server.ask("GET", f"/assets/{file['id']}")
    except Refused as error:
        if error.status in (400, 404):
            return False
        raise
    return True


def clean(server, text):
    for secret, word in ((server.key, "[klucz]"), (server.address, "[adres]"),
                         (server.address.split("://")[-1], "[adres]")):
        if secret:
            text = text.replace(secret, word)
    return text


def main():
    command, address, *rest = sys.argv[1:]
    if command == "adres":
        print(completed(address))
        return 0
    server = Server(address, sys.stdin.read().strip())
    if command == "uprawnienia":
        return permissions(server)
    if command == "log":
        with open(rest[0], errors="replace") as log, open(rest[1], "w") as out:
            out.write(clean(server, log.read()))
        return 0
    if command == "ocen":
        return judge(server, *rest)
    if command == "wyslane":
        number = len(uploaded(rest[0])[0])
        if number:
            print(counted(number, "plik, który", "pliki, które", "plików, które"))
        return 0
    try:
        return delete(server, rest[0])
    except (Refused, OSError, ValueError) as error:
        print(clean(server, f"Nie udało się usunąć: {error}"))
        return 1


if __name__ == "__main__":
    try:
        sys.exit(main())
    except KeyboardInterrupt:
        sys.exit(130)
