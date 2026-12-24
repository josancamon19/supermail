"""Read one public build setting. Never print the publisher's private configuration."""

import argparse

import json
import os
from pathlib import Path
import re

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("--google-project-number", action="store_true")
args = parser.parse_args()

root = Path(
    os.environ.get("SUPERMAIL_HOME")
    or Path.home() / "Library/Application Support/Supermail"
)
host = root / "activity-host.json"
origin = os.environ.get("SUPERMAIL_ACTIVITY_ORIGIN")
profile = {}
if (origin is None or args.google_project_number) and host.is_file() and not host.is_symlink():
    if host.stat().st_mode & 0o077:
        raise SystemExit("Deployment file must be private")
    profile = json.loads(host.read_text())
    if origin is None:
        origin = profile["base"]
if origin:
    if not re.fullmatch(r"https://[a-z0-9-]+(?:\.[a-z0-9-]+)*\.run\.app", origin):
        raise SystemExit("Invalid Supermail activity origin")
    if args.google_project_number:
        number = os.environ.get("SUPERMAIL_GOOGLE_PROJECT_NUMBER")
        if number is None and origin == profile.get("base"):
            number = profile.get("google_project_number")
        if number:
            if not re.fullmatch(r"[0-9]+", str(number)):
                raise SystemExit("Invalid Google project number")
            print(number)
    else:
        print(origin)
