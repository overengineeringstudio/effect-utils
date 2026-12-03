#!/usr/bin/env python3
"""Fail if any executable image in a Release app carries the control SDK.

Adapted from the native adoption's symbol/string/dependency inspection. This
checks the linked binary, not whether DEBUG guards prevented registration.
"""
import argparse
import json
from pathlib import Path
import re
import subprocess

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("app", type=Path, help="Release .app bundle or executable")
parser.add_argument("--source-provenance", action="append", default=[], metavar="FILE.swift",
                    help="Allow only this exact source basename/object provenance in strings, never symbols")
args = parser.parse_args()
if not args.app.exists():
    parser.error("Release app/executable does not exist")
needles = re.compile(r"AppControl|APPCTL_|broker\.register")
magic_numbers = {b"\xcf\xfa\xed\xfe", b"\xfe\xed\xfa\xcf", b"\xce\xfa\xed\xfe", b"\xfe\xed\xfa\xce",
                 b"\xca\xfe\xba\xbe", b"\xbe\xba\xfe\xca", b"\xca\xfe\xba\xbf", b"\xbf\xba\xfe\xca"}
provenance = set(args.source_provenance)
if any(Path(name).name != name or not name.endswith(".swift") for name in provenance):
    parser.error("Source provenance must be a .swift basename, not a path or pattern")
paths = [args.app] if args.app.is_file() else sorted(args.app.rglob("*"))
images = []
for path in paths:
    if not path.is_file():
        continue
    with path.open("rb") as source:
        if source.read(4) not in magic_numbers:
            continue
    image = {"path": str(path.relative_to(args.app) if args.app.is_dir() else path.name),
             "sourceProvenanceOnly": [], "matches": {}}
    for label, command in [("symbols", ["nm", "-j"]), ("strings", ["strings", "-a"]), ("linkedImages", ["otool", "-L"])]:
        output = subprocess.run([*command, str(path)], capture_output=True, text=True, check=True).stdout
        matches = []
        for line in output.splitlines():
            if not needles.search(line):
                continue
            source_only = label == "strings" and any(
                line == name or ("/Objects-normal/" in line and line.endswith("/" + Path(name).stem + ".o"))
                for name in provenance)
            if source_only:
                image["sourceProvenanceOnly"].append(line)
            else:
                matches.append(line)
        image["matches"][label] = matches
    images.append(image)
absent = bool(images) and not any(matches for image in images for matches in image["matches"].values())
print(json.dumps({"remoteControlAbsent": absent, "images": images}, indent=2))
if not absent:
    raise SystemExit("Release SDK absence assertion failed (or no executable image was found)")
