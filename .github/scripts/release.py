#!/usr/bin/env python3
"""Releases laravel-byl when a new laravel-rust comes out. RELEASING.md describes the process.

`release.py plan` only prints what a run would do. The other commands belong to the Release workflow.
"""

import json
import os
import re
import subprocess
import sys
import tomllib
import urllib.request
from pathlib import Path

CRATE = "laravel-byl"
FRAMEWORK = "laravel-rust"
BRANCH = "auto/laravel-rust"
BOT = "github-actions[bot]"
BOT_EMAIL = "41898282+github-actions[bot]@users.noreply.github.com"


# Versions are tuples of numbers. Text from crates.io only gets past these patterns as digits.

def stable(text):
    """(0, 8, 1) for "0.8.1", None for a pre-release or anything unexpected."""
    match = re.fullmatch(r"(\d+)\.(\d+)\.(\d+)(?:\+[0-9A-Za-z.-]+)?", text, re.ASCII)
    return match and tuple(int(part) for part in match.groups())


def series(parts):
    """The part Cargo treats as compatible: (0, 8) for 0.8.1, (1,) for 1.2.3."""
    return parts[:1] if parts[0] else parts[:2]


def dotted(parts):
    return ".".join(map(str, parts))


def requirement(texts):
    """The one series that every given requirement asks for."""
    if len(set(texts)) != 1 or not re.fullmatch(r"\^?\d+(\.\d+){0,2}", texts[0], re.ASCII):
        sys.exit(f"Expected one plain {FRAMEWORK} requirement, found {texts}")
    return series(tuple(int(part) for part in texts[0].lstrip("^").split(".")))


def manifest_requirement(manifest):
    tables = [manifest.get(name, {}) for name in ("dependencies", "dev-dependencies", "build-dependencies")]
    return requirement([table[FRAMEWORK]["version"] for table in tables if FRAMEWORK in table])


def decide(manifest, framework_index, crate_index):
    """What to do: (action, laravel-byl version, laravel-rust series, reason)."""
    version = stable(manifest["package"]["version"])
    if not version:
        sys.exit(f"{CRATE} {manifest['package']['version']} is not a stable version")
    required = manifest_requirement(manifest)

    published = {stable(entry["vers"]): entry for entry in crate_index if stable(entry["vers"])}
    released = requirement([dep["req"] for dep in published[max(published)]["deps"] if dep["name"] == FRAMEWORK])
    usable = [stable(entry["vers"]) for entry in framework_index if stable(entry["vers"]) and not entry["yanked"]]
    # Nobody could install a release whose laravel-rust was yanked in the meantime.
    installable = required in map(series, usable)
    if version not in published and required > released and installable:
        return "resume", version, required, f"{dotted(version)} is on main but not on crates.io"

    newest = max(usable, default=(0, 0, 0))
    if series(newest) > required:
        major, minor, _ = max(version, *published)
        bumped = (major + 1, 0, 0) if major else (0, minor + 1, 0)
        return "upgrade", bumped, series(newest), f"{FRAMEWORK} {dotted(newest)} is out"

    return "none", version, required, f"nothing newer than {FRAMEWORK} {dotted(required)}, the newest is {dotted(newest)}"


def index(crate):
    url = f"https://index.crates.io/{crate[:2]}/{crate[2:4]}/{crate}"
    request = urllib.request.Request(url, headers={"User-Agent": "release-check"})
    with urllib.request.urlopen(request, timeout=30) as response:
        return [json.loads(line) for line in response.read().splitlines()]


def read_manifest():
    return tomllib.loads(Path("Cargo.toml").read_text())


def replace(path, pattern, value, count=0):
    text, found = re.subn(pattern, lambda match: match[1] + value + match[2], Path(path).read_text(), count=count, flags=re.M)
    if not found:
        sys.exit(f"Nothing to update in {path}")
    Path(path).write_text(text)


def edit(version, required):
    replace("Cargo.toml", r'^(version = ")[^"]+(")', dotted(version), count=1)
    replace("Cargo.toml", rf'^({FRAMEWORK} = \{{ version = ")[^"]+(")', dotted(required))
    replace("README.md", rf'^({CRATE} = (?:\{{ version = )?")[^"]+(")', dotted(series(version)))
    entry = f"## {dotted(version)}\n\n- Requires `{FRAMEWORK}` {dotted(required)}.\n\n"
    replace("CHANGELOG.md", r"\A(# Changelog\n\n)()", entry)
    if manifest_requirement(read_manifest()) != required:
        sys.exit(f"Cargo.toml still asks for another {FRAMEWORK}")


def run(*command, check=True):
    result = subprocess.run(command, check=check, stdout=subprocess.PIPE, text=True)
    return result.stdout.strip() if result.returncode == 0 else ""


def commit_of(ref):
    return run("git", "rev-parse", "--verify", "--quiet", f"{ref}^{{commit}}", check=False)


def pull_requests():
    """Pull requests from the update branch. A fork can use the same branch name, so those are left out."""
    fields = "number,title,state,headRefOid,isCrossRepository"
    found = json.loads(run("gh", "pr", "list", "--head", BRANCH, "--state", "all", "--json", fields))
    return [pull for pull in found if not pull["isCrossRepository"]]


def has_a_persons_work(tip):
    """Whether the branch has commits of a person that no finished pull request has kept."""
    # The committer counts too: amending the bot's commit keeps the bot as its author.
    people = set(run("git", "log", "--format=%ae%n%ce", f"origin/main..{tip}").splitlines()) - {BOT_EMAIL}
    if not people:
        return False
    return not any(pull["state"] != "OPEN" and pull["headRefOid"] == tip for pull in pull_requests())


def output(**values):
    with open(os.environ["GITHUB_OUTPUT"], "a") as file:
        file.writelines(f"{name}={value}\n" for name, value in values.items())


def prepare():
    """Finds the commit to check and release, making it when there is a new laravel-rust."""
    if os.environ.get("GITHUB_REF_TYPE") == "tag":
        output(action="tag", sha=commit_of("HEAD"), tag=os.environ["GITHUB_REF_NAME"])
        return

    action, version, required, reason = decide(read_manifest(), index(FRAMEWORK), index(CRATE))
    print(f"{action}: {reason}")
    tag = f"v{dotted(version)}"
    if action == "resume":
        output(action=action, sha=commit_of(f"refs/tags/{tag}") or commit_of("HEAD"), tag=tag)
    if action != "upgrade":
        return

    tip = commit_of(f"origin/{BRANCH}")
    if tip and has_a_persons_work(tip):
        print(f"::warning::{BRANCH} has commits by a person, so it is left to them. Merge or delete it to go on.")
        return

    edit(version, required)
    # If this fails, so does CI: on the version itself, or because `cargo publish --dry-run` refuses a Cargo.lock that
    # the steps before it had to repair.
    subprocess.run(["cargo", "update", "--workspace"], check=False)
    if os.environ["GITHUB_REF"] != "refs/heads/main":
        print("Not on main, so the update stops here:\n" + run("git", "diff"))
        return
    run("git", "-c", f"user.name={BOT}", "-c", f"user.email={BOT_EMAIL}",
        "commit", "--all", "--message", f"Require {FRAMEWORK} {dotted(required)}")
    branch = BRANCH
    if os.environ.get("DRY_RUN") == "true":
        branch += "-dry-run"
        tip = commit_of(f"origin/{branch}")
    # An unchanged update keeps its commit, so an open pull request isn't pushed to every day.
    same = tip and run("git", "rev-parse", "HEAD^{tree}", "HEAD^") == run("git", "rev-parse", f"{tip}^{{tree}}", f"{tip}^")
    if not same:
        run("git", "push", f"--force-with-lease=refs/heads/{branch}:{tip}", "origin", f"HEAD:refs/heads/{branch}")
    output(action=action, sha=tip if same else commit_of("HEAD"), tag=tag)


def land():
    """Moves main to the checked commit and tags it, both or neither."""
    sha, tag = os.environ["SHA"], os.environ["TAG"]
    if os.environ["ACTION"] == "upgrade" and commit_of(f"origin/{BRANCH}") != sha:
        sys.exit(f"::error::{BRANCH} changed during the checks, so nothing is released.")
    tagged = commit_of(f"refs/tags/{tag}")
    if tagged == sha:
        print(f"{tag} is already there")
    elif tagged:
        sys.exit(f"::error::{tag} is already on another commit, {tagged}")
    elif subprocess.run(["git", "push", "--atomic", "origin", f"{sha}:refs/heads/main", f"{sha}:refs/tags/{tag}"]).returncode:
        sys.exit("::error::main was not changed. If it moved during the checks, the next run starts over from it.")


def failure():
    """The failed step and the end of its log."""
    repo, run_id = os.environ["GITHUB_REPOSITORY"], os.environ["GITHUB_RUN_ID"]
    jobs = json.loads(run("gh", "api", f"repos/{repo}/actions/runs/{run_id}/jobs"))["jobs"]
    job = next(job for job in jobs if job["conclusion"] == "failure")
    step = next((step["name"] for step in job["steps"] if step["conclusion"] == "failure"), job["name"])
    logs = ("gh", "api", f"repos/{repo}/actions/jobs/{job['id']}/logs")
    # A newer gh prints nothing for a coloured log without the option; an older one doesn't know the option.
    log = run(*logs, "--allow-escape-sequences", check=False) or run(*logs, check=False)
    log = log.split("##[error]")[0].rsplit("##[group]")[-1].replace("`", "'")
    lines = [re.sub(r"^\S+Z |\x1b\[[0-9;]*m", "", line) for line in log.splitlines()]
    return step, "\n".join(lines[-60:])[-20000:]


def report():
    """Opens the pull request for an update that failed the checks, or updates the open one."""
    sha, tag = os.environ["SHA"], os.environ["TAG"]
    title = run("git", "log", "-1", "--format=%s", sha)
    step, log = failure()
    url = "{GITHUB_SERVER_URL}/{GITHUB_REPOSITORY}/actions/runs/{GITHUB_RUN_ID}".format(**os.environ)
    body = f"""`{step}` failed on {sha} ([run]({url})), so {CRATE} {tag} was not published and main is unchanged.

To fix it, push to this branch and merge once CI passes. The next daily run tags and publishes what was merged; running
the Release workflow by hand does it at once. Until then the checks run again every day, unless the branch has commits
by a person: then it is left alone.

```
{log}
```
"""
    pulls = pull_requests()
    number = next((str(pull["number"]) for pull in pulls if pull["state"] == "OPEN"), None)
    if number:
        run("gh", "pr", "edit", number, "--title", title, "--body", body)
    elif any(pull["state"] == "CLOSED" and pull["title"] == title for pull in pulls):
        print(f'"{title}" was closed without merging, so it is not opened again')
    else:
        run("gh", "pr", "create", "--base", "main", "--head", BRANCH, "--title", title, "--body", body)


if __name__ == "__main__":
    command = sys.argv[1] if len(sys.argv) == 2 else ""
    if command == "plan":
        action, version, required, reason = decide(read_manifest(), index(FRAMEWORK), index(CRATE))
        print(f"{action}: {reason} ({CRATE} {dotted(version)}, {FRAMEWORK} {dotted(required)})")
    elif command in ("prepare", "land", "report") and os.environ.get("GITHUB_ACTIONS") == "true":
        {"prepare": prepare, "land": land, "report": report}[command]()
    else:
        sys.exit(__doc__)
