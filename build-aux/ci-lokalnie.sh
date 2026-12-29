#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
#
# A rehearsal of CI on this computer, to be run before a push to main: the
# runners of GitHub are slower and have fewer cores, and races of the tests
# that pass here showed only there. The steps are those of
# .github/workflows/ci.yml of COMMIT, read from that file, in the container
# image the file names, under podman without root: two cores, slowed down,
# and the memory of a runner. A quota of time would slow them too, but
# nproc and Rust take a quota of 1.4 cores for one, and the tests and the
# app would run on one thread; the two cores are shared instead with one
# process per core that only spins, at a lower priority.
#
# The steps of the job before its first action (installing the packages)
# are made into an image once, kept by podman under a name with a sum of
# them; CI_FRESH=1 makes it again, with the packages of today. The
# checkout is a clone of COMMIT; the cache of Cargo, as actions/cache keeps
# it, is kept in WORK/cache by its key and copied into the container, so
# that the dependencies are built as on GitHub, once for each Cargo.lock.
# The steps that run only after a failure run only then; what
# actions/upload-artifact would keep is copied into the report. Any other
# action or expression stops the rehearsal: ci.yml then asks for more than
# this script knows.
#
# Nothing of the session is touched: the container has a /run, a /tmp and
# a home of its own, and the cards of the computer are not in it. A
# report of each run is in WORK/YYYYmmdd-HHMMSS-COMMIT: the log of the
# steps, the time of each, and the log of the tests.
#
# Before a push to main: build-aux/check.sh, then this three times in a
# row, each green.
#
# It needs podman and, to read ci.yml, Python with PyYAML
# (python3-pyyaml), which the app and its tests do not need.
#
# Usage: build-aux/ci-lokalnie.sh [COMMIT]
#   CI_CORES   the cores (default 6,7: two that share no core with another)
#   CI_SLOW    the nice of the spinning processes (default 4: the steps
#              get about 70 % of the cores; off: none)
#   CI_MEMORY  the memory (default 16g, as a runner of a public repository)
#   CI_WORK    where the reports and the cache go (~/.cache/harvest/ci-lokalnie)
#   CI_REPO    the repository of COMMIT (the one of this script)
#   CI_STEPS=1 only prints the steps it would run
set -eu
repo=${CI_REPO:-$(cd "$(dirname "$0")/.." && pwd)}
commit=$(git -C "$repo" rev-parse --verify "${1:-HEAD}^{commit}")
short=$(git -C "$repo" rev-parse --short "$commit")
cores=${CI_CORES:-6,7}
slow=${CI_SLOW:-4}
memory=${CI_MEMORY:-16g}
work=${CI_WORK:-${XDG_CACHE_HOME:-$HOME/.cache}/harvest/ci-lokalnie}
run=$work/$(date +%Y%m%d-%H%M%S)-$short-$$
mkdir -p "$run/out" "$work/cache"

# The checkout: a clone of the commit alone, as actions/checkout makes one.
git clone -q --no-local "$repo" "$run/src"
git -C "$run/src" -c advice.detachedHead=false checkout -q "$commit"

# The steps of ci.yml of the commit, into scripts.
python3 -I - "$run/src/.github/workflows/ci.yml" "$run" "$run/src" << 'PY'
import hashlib, json, pathlib, re, shlex, sys
import yaml

path, run, src = pathlib.Path(sys.argv[1]), pathlib.Path(sys.argv[2]), pathlib.Path(sys.argv[3])
flow = yaml.safe_load(path.read_text(encoding="utf-8"))
jobs = flow["jobs"]
if len(jobs) != 1:
    sys.exit(f"ci-lokalnie: one job is known, ci.yml has {len(jobs)}")
(job,) = jobs.values()
container = job["container"]
image = container["image"] if isinstance(container, dict) else container
options = shlex.split(container.get("options", "")) if isinstance(container, dict) else []
EXPRESSION = re.compile(r"\$\{\{\s*(.*?)\s*\}\}")


def expand(text):
    """The expressions this script knows: hashFiles of one file."""
    def one(match):
        files = re.fullmatch(r"hashFiles\('([^']+)'\)", match[1])
        if not files:
            sys.exit(f"ci-lokalnie: unknown expression {match[0]}")
        return hashlib.sha256((src / files[1]).read_bytes()).hexdigest()
    return EXPRESSION.sub(one, text)


# The steps before the first action make the image.
first_action = next(i for i, s in enumerate(job["steps"]) if "uses" in s)
image_steps = [s for s in job["steps"][:first_action] if "run" in s]
steps = job["steps"][first_action:]
plan = []
for n, step in enumerate(steps):
    when = step.get("if", "success()")
    if when not in ("success()", "failure()", "always()"):
        sys.exit(f"ci-lokalnie: unknown condition {when!r}")
    entry = {"name": step.get("name") or step.get("uses"), "when": when}
    if "run" in step:
        script = run / f"step-{n:02}.sh"
        script.write_text(expand(step["run"]), encoding="utf-8")
        entry["run"] = script.name
    else:
        action = step["uses"].split("@")[0]
        given = {k: expand(str(v)) for k, v in step.get("with", {}).items()}
        if action == "actions/checkout":
            entry["checkout"] = True
        elif action == "actions/cache":
            entry["cache"] = {"key": given["key"], "paths": given["path"].split()}
        elif action == "actions/upload-artifact":
            entry["artifact"] = given["path"]
        else:
            sys.exit(f"ci-lokalnie: unknown action {action}")
    plan.append(entry)
install = "".join(s["run"] for s in image_steps)
(run / "image.sh").write_text(install, encoding="utf-8")
(run / "plan.json").write_text(json.dumps({
    "image": image,
    "options": options,
    "env": {k: str(v) for k, v in job.get("env", {}).items()},
    "timeout": job.get("timeout-minutes", 360),
    "tag": hashlib.sha256((image + "\n" + install).encode()).hexdigest()[:16],
    "steps": plan,
}, indent=1), encoding="utf-8")
PY

get() { python3 -I -c "import json,sys; print(json.load(open(sys.argv[1]))[sys.argv[2]])" "$run/plan.json" "$1"; }
image=$(get image)
tag=localhost/harvest-ci-lokalnie:$(get tag)
timeout=$(get timeout)
if [ "${CI_STEPS:-}" = 1 ]; then
    python3 -I -c "
import json, sys
plan = json.load(open(sys.argv[1]))
print('image:', plan['image'], plan['options'])
for s in plan['steps']:
    print(s['when'], s['name'], {k: v for k, v in s.items() if k not in ('name', 'when')})
" "$run/plan.json"
    rm -rf "$run"
    exit 0
fi

# The image: the steps of installing on the image of ci.yml.
if [ "${CI_FRESH:-}" = 1 ] || ! podman image exists "$tag"; then
    case $image in
        */*) from=$image ;;
        *) from=docker.io/library/$image ;;
    esac
    podman pull -q "$from" > /dev/null
    printf 'FROM %s\nCOPY image.sh /image.sh\nRUN bash -e /image.sh && rm /image.sh\n' "$from" \
        > "$run/Containerfile"
    podman build -q -t "$tag" -f "$run/Containerfile" "$run" > "$run/out/image.log" 2>&1
fi

# Inside: the steps one by one, as the runner takes them, in a bash -e of
# their own, with the time of each.
cat > "$run/inside.sh" << 'INSIDE'
set -u
plan=/ci/plan.json
workspace=$GITHUB_WORKSPACE
mkdir -p "$workspace" "$HOME"
cd "$workspace"
echo "cores $(nproc), memory $(($(cat /sys/fs/cgroup/memory.max) / 1048576)) MiB" >&2
failed=0
count=$(python3 -I -c "import json; print(len(json.load(open('$plan'))['steps']))")
n=0
while [ "$n" -lt "$count" ]; do
    eval "$(python3 -I - "$plan" "$n" << 'PY'
import json, shlex, sys
s = json.load(open(sys.argv[1]))["steps"][int(sys.argv[2])]
for key in ("name", "when", "run", "checkout", "artifact"):
    print(f"{key}={shlex.quote(str(s.get(key, '')))}")
cache = s.get("cache")
print(f"key={shlex.quote(cache['key'] if cache else '')}")
print(f"paths={shlex.quote(' '.join(cache['paths']) if cache else '')}")
PY
)"
    n=$((n + 1))
    case $when in
        'success()') [ "$failed" = 0 ] || continue ;;
        'failure()') [ "$failed" = 1 ] || continue ;;
    esac
    echo "::: $name" >&2
    started=$(date +%s)
    status=0
    if [ -n "$run" ]; then
        bash -e "/ci/$run" || status=$?
    elif [ -n "$checkout" ]; then
        cp -a /src/. "$workspace/" || status=$?
    elif [ -n "$key" ]; then
        # Restored if kept; kept after the run if it was not.
        echo "$key $paths" > /ci-cache-wanted
        if [ -d "/cache/$key" ]; then
            for p in $paths; do
                target=$(eval echo "$p")
                kept=/cache/$key/$(echo "$p" | tr '/~' '__')
                [ -d "$kept" ] || continue
                mkdir -p "$target"
                cp -a "$kept/." "$target/"
            done
            echo "cache restored: $key" >&2
        else
            echo "cache not found: $key" >&2
        fi
    elif [ -n "$artifact" ]; then
        mkdir -p /out/artifact
        for f in $(eval echo "$artifact"); do
            [ -e "$f" ] && cp "$f" /out/artifact/
        done
    fi
    printf '%s\t%s\t%s\n' "$name" "$status" "$(($(date +%s) - started))" >> /out/steps.tsv
    [ "$status" = 0 ] || failed=1
done
# The post step of actions/cache keeps what a missed key had, after a run
# without errors.
if [ "$failed" = 0 ] && [ -s /ci-cache-wanted ]; then
    read -r key paths < /ci-cache-wanted
    if [ ! -d "/cache/$key" ]; then
        mkdir -p "/cache/$key.new"
        for p in $paths; do
            target=$(eval echo "$p")
            kept=/cache/$key.new/$(echo "$p" | tr '/~' '__')
            [ -d "$target" ] && mkdir -p "$kept" && cp -a "$target/." "$kept/"
        done
        mv "/cache/$key.new" "/cache/$key"
    fi
fi
[ -f "$workspace/build/meson-logs/testlog.txt" ] && cp "$workspace/build/meson-logs/testlog.txt" /out/
exit $failed
INSIDE

options=$(python3 -I -c "import json,shlex,sys; print(shlex.join(json.load(open(sys.argv[1]))['options']))" "$run/plan.json")
envs=$(python3 -I -c "
import json, shlex, sys
for k, v in json.load(open(sys.argv[1]))['env'].items():
    print(shlex.quote(f'--env={k}={v}'))" "$run/plan.json" | tr '\n' ' ')
spinning=
trap 'podman rm -f -t 0 "ci-lokalnie-$$" > /dev/null 2>&1 || true; [ -z "$spinning" ] || kill $spinning 2> /dev/null || true; rm -rf "$run/src"' EXIT
# Ctrl+C ends the rehearsal: the container runs in the background, which
# the signal does not reach, and the trap above removes it.
trap 'exit 130' INT TERM
if [ "$slow" != off ]; then
    for _ in $(seq "$(taskset -c "$cores" nproc)"); do
        taskset -c "$cores" nice -n "$slow" sh -c 'while :; do :; done' &
        spinning="$spinning $!"
    done
fi
started=$(date +%s)
status=0
# shellcheck disable=SC2086 # the options of ci.yml and the environment, as words
# Podman without root has no cpuset, nor does it pass on the cores of
# taskset: the steps are put on the cores inside, where the numbers of the
# cores are those of the computer.
timeout "$((timeout * 60))" podman run --rm --name "ci-lokalnie-$$" \
    --memory="$memory" --memory-swap="$memory" \
    $options $envs \
    --env HOME=/github/home --env CI=true --env GITHUB_ACTIONS=true \
    --env GITHUB_WORKSPACE=/__w/harvest/harvest \
    -v "$run/src:/src:ro" -v "$run:/ci:ro" -v "$run/out:/out" -v "$work/cache:/cache" \
    "$tag" taskset -c "$cores" sh /ci/inside.sh > "$run/out/log.txt" 2>&1 &
wait "$!" || status=$?
took=$(($(date +%s) - started))
rm -rf "$run/src"
tests=$(grep -oE 'harvest:(tour|cargo-test) +(OK|FAIL) +[0-9.]+s' "$run/out/log.txt" | sort -u |
    awk '{print $1 " " $2 " " $3}' | tr '\n' ';')
if [ "$status" = 0 ]; then
    echo "ci-lokalnie: $short green in ${took} s; $tests; $run"
else
    failed=$(grep -E 'tour: FAILED|^test .* FAILED|panicked at' "$run/out/log.txt" | sed 's/.*tour: FAILED: //' | sort -u | head -5)
    echo "ci-lokalnie: $short RED ($status) in ${took} s; $tests; $run"
    [ -n "$failed" ] && printf '  %s\n' "$failed" | cut -c1-200
fi
exit "$status"
