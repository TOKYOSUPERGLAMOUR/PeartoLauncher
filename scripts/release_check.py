#!/usr/bin/env python3
"""Check release metadata and evidence. This is not a legal or security audit."""
import argparse
import csv
import hashlib
import json
import re
from pathlib import Path
from urllib.parse import urlsplit

ROOT = Path(__file__).resolve().parents[1]
HEX = re.compile(r"[0-9a-fA-F]{64}\Z")


def check():
    errors, blockers = [], []
    entries = json.loads((ROOT / 'crates/peartolauncher/src/catalog.json').read_text(encoding='utf-8'))
    seen = set()
    files = 0
    for entry in entries:
        ident = entry['id']
        if ident in seen:
            errors.append(f'Duplicate catalog ID: {ident}')
        seen.add(ident)
        for resource in entry['files']:
            files += 1
            name = f"{ident}/{resource['name']}"
            url = urlsplit(resource['url'])
            if url.scheme != 'https' or not url.hostname or url.username or url.password:
                errors.append(f'Non-HTTPS or credential-bearing URL: {name}')
            digest = resource.get('sha256', '')
            if not digest:
                blockers.append(f'Missing trusted SHA-256: {name}')
            elif not HEX.fullmatch(digest):
                errors.append(f'Malformed SHA-256: {name}')
    with (ROOT / 'docs/ARTWORK_RIGHTS.tsv').open(encoding='utf-8', newline='') as stream:
        rows = list(csv.DictReader(stream, delimiter='\t'))
    assets = {p.relative_to(ROOT).as_posix() for p in (ROOT / 'assets').rglob('*')
              if p.is_file() and p.suffix.lower() in {'.webp', '.png', '.jpg', '.jpeg', '.ico', '.svg', '.gif'}}
    recorded = set()
    for row in rows:
        name = row['file']
        if name in recorded:
            errors.append(f'Duplicate artwork record: {name}')
        recorded.add(name)
        if name not in assets:
            errors.append(f'Unknown artwork record: {name}')
            continue
        digest = hashlib.sha256((ROOT / name).read_bytes()).hexdigest()
        if digest != row['sha256'].lower():
            errors.append(f'Artwork changed since review: {name}')
        if row['rights_status'] != 'VERIFIED' or not row.get('approval_evidence', '').strip():
            blockers.append(f'Artwork permission not documented: {name}')
    for name in sorted(assets - recorded):
        blockers.append(f'Artwork not in review register: {name}')
    print(f'Catalog: {len(entries)} entries, {files} downloads; artwork: {len(assets)} files.')
    return errors, blockers


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--strict', action='store_true', help='Reject unresolved public-release evidence')
    args = parser.parse_args()
    errors, blockers = check()
    for problem in errors:
        print('ERROR:', problem)
    for problem in blockers:
        print('OPEN:', problem)
    print(f'{len(errors)} metadata errors; {len(blockers)} open evidence items.')
    return 1 if errors or (args.strict and blockers) else 0


if __name__ == '__main__':
    raise SystemExit(main())
