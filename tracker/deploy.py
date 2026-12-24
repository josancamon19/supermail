"""Provision the optional receiver in the active Google Cloud project.
All deployment metadata and credentials live outside the repository.
"""

import argparse
import subprocess as sp
import json
import os
import pathlib
import tempfile
import secrets
import sys
import hashlib
import re
import http.client

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument(
    "operation",
    choices=("init", "publish", "activate", "verify", "prepare-google", "google"),
)
operation = parser.parse_args().operation
os.umask(0o077)
base = pathlib.Path(
    os.environ.get("SUPERMAIL_HOME")
    or pathlib.Path.home() / "Library/Application Support/Supermail"
)
if not base.is_dir() or base.is_symlink() or base.stat().st_mode & 0o077:
    raise SystemExit("Supermail needs a private profile directory.")
workspace = pathlib.Path(__file__).resolve().parent
deploy = base / "activity-host.json"
region = "us-west1"


def run(*args, want=False):
    p = sp.run(["gcloud", *args, "--quiet"], capture_output=True, text=True)
    if p.returncode:
        print("ERROR", args[0], args[1], flush=True)
        (base / "activity-deploy-error.log").write_text(p.stderr)
        sys.exit(2)
    if want:
        return p.stdout.strip()


def save(d, location=deploy):
    with tempfile.NamedTemporaryFile(mode="w", dir=base, delete=False) as f:
        json.dump(d, f)
    os.replace(f.name, location)


project = run("config", "get-value", "project", want=True)
if not re.fullmatch(r"[a-z0-9-]+", project):
    raise SystemExit("Select a project in gcloud first.")
account = json.loads((base / "account.json").read_text())["email"].lower()
active = run(
    "auth", "list", "--filter=status:ACTIVE", "--format=value(account)", want=True
).lower()
if not account or account != active:
    raise SystemExit("The active gcloud and Supermail accounts must match.")
if not deploy.exists():
    if operation != "init":
        raise SystemExit("Run init first.")
    suffix = secrets.token_hex(6)
    save(
        {
            "key": secrets.token_urlsafe(32),
            "project": project,
            "service": "supermail-events-" + suffix,
            "bucket": "supermail-activity-" + suffix,
            "region": region,
            "owner": hashlib.sha256(account.encode()).hexdigest(),
        }
    )
d = json.loads(deploy.read_text())
if (
    d["project"] != project
    or d["owner"] != hashlib.sha256(account.encode()).hexdigest()
):
    raise SystemExit("The deployment belongs to another project or account.")
region = d["region"]
svc = d["service"]
bucket = d["bucket"]
sa = svc + "@" + project + ".iam.gserviceaccount.com"
if operation == "init":
    if d.get("ready"):
        print("Activity storage already initialized.")
        sys.exit(0)
    if not d.get("sa"):
        run(
            "iam",
            "service-accounts",
            "create",
            svc,
            "--project",
            project,
            "--display-name=Supermail activity writer",
        )
        d["sa"] = True
        save(d)
        print("Dedicated identity created", flush=True)
    if not d.get("storage"):
        run(
            "storage",
            "buckets",
            "create",
            "gs://" + bucket,
            "--project",
            project,
            "--location=" + region,
            "--uniform-bucket-level-access",
            "--public-access-prevention",
            "--soft-delete-duration=0",
        )
        d["storage"] = True
        save(d)
        print("Private bucket created", flush=True)
    with tempfile.TemporaryDirectory() as tmp:
        life = pathlib.Path(tmp) / "lifecycle.json"
        life.write_text(
            json.dumps(
                {
                    "rule": [
                        {
                            "action": {"type": "Delete"},
                            "condition": {"age": 90, "matchesPrefix": ["events/"]},
                        }
                    ]
                }
            )
        )
        run(
            "storage",
            "buckets",
            "update",
            "gs://" + bucket,
            "--lifecycle-file=" + str(life),
        )
        key = pathlib.Path(tmp) / "key"
        key.write_text(d["key"])
        run("storage", "cp", str(key), "gs://" + bucket + "/config/key")
    for role in ["roles/storage.objectCreator", "roles/storage.objectViewer"]:
        run(
            "storage",
            "buckets",
            "add-iam-policy-binding",
            "gs://" + bucket,
            "--member=serviceAccount:" + sa,
            "--role=" + role,
        )
    d["ready"] = True
    save(d)
    print("Private object access and expiration set", flush=True)
elif operation == "publish":
    if not d.get("ready"):
        raise SystemExit("Finish init first.")
    import shutil

    # One independent signing root for shared installs. The original Mac's
    # key cannot authenticate another installation or derive its secret.
    with tempfile.TemporaryDirectory() as tmp:
        fresh = pathlib.Path(tmp) / "shared-v2"
        fresh.write_text(secrets.token_urlsafe(32))
        run(
            "storage",
            "cp",
            "--no-clobber",
            str(fresh),
            "gs://" + bucket + "/config/shared-v2",
        )

    with tempfile.TemporaryDirectory() as tmp:
        for n in ("Dockerfile", "server.mjs"):
            shutil.copyfile(workspace / n, pathlib.Path(tmp) / n)
        run(
            "run",
            "deploy",
            svc,
            "--project=" + project,
            "--source=" + tmp,
            "--region=" + region,
            "--service-account=" + sa,
            "--max=1",
            "--max-instances=1",
            "--min=0",
            "--concurrency=40",
            "--cpu=1",
            "--memory=256Mi",
            "--timeout=15s",
            "--no-invoker-iam-check",
            "--update-env-vars=BUCKET=" + bucket,
        )
    d["base"] = run(
        "run",
        "services",
        "describe",
        svc,
        "--region=" + region,
        "--project=" + project,
        "--format=value(status.url)",
        want=True,
    )
    if not re.fullmatch(r"https://[a-z0-9.-]+\.run\.app", d["base"]):
        raise SystemExit("Invalid Cloud Run URL.")
    save(d)
    print("HTTPS service deployed", flush=True)
elif operation == "prepare-google":
    # Keep the published application's OAuth audience and quotas separate
    # from the billing project and from the publisher's personal clients.
    if not d.get("google_project"):
        app_project = "supermail-desktop-" + secrets.token_hex(5)
        run(
            "projects",
            "create",
            app_project,
            "--name=Supermail Desktop",
            "--no-enable-cloud-apis",
        )
        d["google_project"] = app_project
        save(d)
        print(
            "Created a separate Supermail Desktop project. No billing account linked.",
            flush=True,
        )
    app_project = d["google_project"]
    if app_project == d["project"] or not re.fullmatch(
        r"supermail-desktop-[a-f0-9]{10}", app_project
    ):
        raise SystemExit("Unexpected publisher project")
    number = run(
        "projects", "describe", app_project, "--format=value(projectNumber)", want=True
    )
    if not number.isdigit():
        raise SystemExit("Publisher project not ready")
    d["google_project_number"] = number
    save(d)
    run(
        "services",
        "enable",
        "gmail.googleapis.com",
        "calendar-json.googleapis.com",
        "--project=" + app_project,
    )
    print("Gmail and Calendar APIs enabled for Supermail Desktop.", flush=True)
elif operation == "google":
    # The public client identifier is the only OAuth field ever hosted.
    # Never auto-discover an unrelated app's credentials on the publisher's Mac.
    client_id = os.environ.get("SUPERMAIL_GOOGLE_CLIENT_ID", "").strip()
    if not client_id and sys.stdin.isatty() and d.get("google_project"):
        auth = "https://console.cloud.google.com/auth/"
        suffix = "?project=" + d["google_project"]
        print("Supermail Desktop  ·  Google sign-in for the Mac download")
        print(
            "1. Set your support and contact emails. Select External for a public app."
        )
        print("   Review Google's user-data policy before you accept it.")
        print("   " + auth + "overview" + suffix)
        print("2. Set your test audience and review the Gmail and Calendar scopes.")
        print("   " + auth + "audience" + suffix)
        print("   " + auth + "scopes" + suffix)
        print("3. Create an OAuth client of type Desktop app for Supermail.")
        print("   " + auth + "clients" + suffix)
        print("Paste only its public client ID. This publishes the ID to the download.")
        print("Keep the client secret and the downloaded JSON private.")
        client_id = input("Public client ID (leave blank to exit)  ").strip()
        if not client_id:
            raise SystemExit("No change made.")
    if not re.fullmatch(
        r"[0-9]+-[a-zA-Z0-9_-]+\.apps\.googleusercontent\.com", client_id
    ):
        raise SystemExit(
            "Set SUPERMAIL_GOOGLE_CLIENT_ID to the public Supermail Desktop OAuth client ID."
        )
    if not d.get("google_project_number") or not client_id.startswith(
        d["google_project_number"] + "-"
    ):
        raise SystemExit(
            "Use the dedicated Supermail Desktop project for this client ID."
        )
    run(
        "run",
        "services",
        "update",
        svc,
        "--project=" + project,
        "--region=" + region,
        "--update-env-vars=GOOGLE_DESKTOP_CLIENT_ID=" + client_id,
    )
    conn = http.client.HTTPSConnection(d["base"][8:], timeout=20)
    conn.request("GET", "/v2/desktop")
    response = conn.getresponse()
    if response.status != 200 or json.loads(response.read()) != {
        "client_id": client_id
    }:
        raise SystemExit("Google client ID check failed.")
    conn.close()
    print("Published Supermail's public Desktop client ID.")
else:
    if not re.fullmatch(r"https://[a-z0-9.-]+\.run\.app", d.get("base", "")):
        raise SystemExit("Publish the Cloud Run service first.")
    client = http.client.HTTPSConnection(d["base"][8:], timeout=20)
    # No redirects, no account data, no activity rows or service details printed.
    for headers, want in [({}, 401), ({"Authorization": "Bearer " + d["key"]}, 200)]:
        client.request("GET", "/v1/events?from=9999999999999", headers=headers)
        response = client.getresponse()
        body = response.read()
        if response.status != want or (
            want == 200 and not isinstance(json.loads(body).get("events"), list)
        ):
            raise SystemExit("Cloud activity authentication check failed.")
    client.close()
    config = {k: d[k] for k in ("owner", "key", "base")}
    profile = base / "activity.json"
    if operation == "activate":
        save(config, profile)
        print("Receiver enabled for the current account. Reopen Supermail.")
    elif (
        not profile.is_file()
        or profile.stat().st_mode & 0o077
        or json.loads(profile.read_text()) != config
    ):
        raise SystemExit(
            "The installed account configuration does not match. Run activate."
        )
    else:
        print("Verified private account configuration and live feed access.")
