#!/usr/bin/env python3
"""Verify release version consistency and macOS bundle metadata."""
import argparse
import json
from pathlib import Path
import tomllib
import xml.etree.ElementTree as ET

ROOT = Path(__file__).resolve().parent.parent


def main():
    parser = argparse.ArgumentParser(description="Validate release version and packaging metadata.")
    parser.add_argument("--tag", help="Optional git tag (e.g. v0.1.2-rc.6) that must match the version.")
    args = parser.parse_args()

    pkg_version = json.loads((ROOT / "package.json").read_text(encoding="utf-8"))["version"]
    tauri_conf = json.loads((ROOT / "src-tauri/tauri.conf.json").read_text(encoding="utf-8"))
    tauri_version = tauri_conf["version"]
    cargo_version = tomllib.loads((ROOT / "src-tauri/Cargo.toml").read_text(encoding="utf-8"))["package"]["version"]

    versions = {
        "package.json": pkg_version,
        "src-tauri/tauri.conf.json": tauri_version,
        "src-tauri/Cargo.toml": cargo_version,
    }
    if len(set(versions.values())) != 1:
        raise SystemExit(f"Version mismatch across manifests: {versions}")

    if args.tag:
        expected = f"v{pkg_version}"
        if args.tag != expected:
            raise SystemExit(f"Tag {args.tag!r} does not match manifest version {expected!r}")

    # Validate macOS plist XML and required audio-input keys.
    macos_bundle = tauri_conf.get("bundle", {}).get("macOS", {})
    for key in ("infoPlist", "entitlements"):
        rel = macos_bundle.get(key)
        if not rel:
            raise SystemExit(f"Missing bundle.macOS.{key} in src-tauri/tauri.conf.json")
        plist_path = ROOT / "src-tauri" / rel
        if not plist_path.is_file():
            raise SystemExit(f"Missing macOS plist file: {plist_path}")
        tree = ET.parse(plist_path)
        keys = {el.text for el in tree.findall(".//key")}
        if key == "infoPlist" and "NSMicrophoneUsageDescription" not in keys:
            raise SystemExit("Info.plist is missing NSMicrophoneUsageDescription")
        if key == "entitlements" and "com.apple.security.device.audio-input" not in keys:
            raise SystemExit("entitlements.plist is missing com.apple.security.device.audio-input")

    print(f"PASS: release metadata consistent ({pkg_version})")


if __name__ == "__main__":
    main()
