#!/usr/bin/env bash
# Checks every relative link in the repository's Markdown: the file exists,
# and a #anchor matches a heading there (GitHub's slug rules). External links
# are not fetched. CI runs it; so the role guides and cheat sheets cannot
# point at sections that moved.
#
#   scripts/check-docs.sh
set -euo pipefail
cd "$(dirname "$0")/.."
exec python3 -I - <<'EOF'
import re, sys, pathlib, unicodedata

root = pathlib.Path(".").resolve()
files = [p for p in root.rglob("*.md")
         if not any(part in {"node_modules", "target", ".git", ".claude", "build"} for part in p.relative_to(root).parts)]

def slug(text):
    text = re.sub(r"`([^`]*)`", r"\1", text)                 # code spans keep their text
    text = re.sub(r"\[([^\]]*)\]\([^)]*\)", r"\1", text)     # links keep their text
    text = text.strip().lower()
    out = []
    for ch in text:
        if ch in " -":
            out.append("-" if ch == " " else ch)
        elif ch == "_" or unicodedata.category(ch)[0] in "LN":
            out.append(ch)
    return "".join(out)

anchors = {}
def anchors_of(path):
    if path not in anchors:
        seen, found, fence = {}, set(), False
        for line in path.read_text(encoding="utf-8").splitlines():
            if line.lstrip().startswith("```"):
                fence = not fence
                continue
            m = None if fence else re.match(r"^(#{1,6})\s+(.*?)\s*#*\s*$", line)
            if m:
                s = slug(m.group(2))
                n = seen.get(s, 0)
                found.add(s if n == 0 else f"{s}-{n}")
                seen[s] = n + 1
        anchors[path] = found
    return anchors[path]

link = re.compile(r"\]\(([^)\s]+)(?:\s+\"[^\"]*\")?\)")
bad = 0
for f in sorted(files):
    fence = False
    for no, line in enumerate(f.read_text(encoding="utf-8").splitlines(), 1):
        if line.lstrip().startswith("```"):
            fence = not fence
        if fence:
            continue
        for target in link.findall(line):
            if re.match(r"^[a-z]+:", target):
                continue
            path, _, anchor = target.partition("#")
            dest = (f.parent / path).resolve() if path else f
            where = f"{f.relative_to(root)}:{no}"
            if not dest.exists():
                print(f"{where}: missing file {target}")
                bad += 1
            elif anchor and dest.suffix == ".md" and anchor not in anchors_of(dest):
                print(f"{where}: no heading for #{anchor} in {dest.relative_to(root)}")
                bad += 1
print(f"{len(files)} Markdown files checked, {bad} broken link(s)")
sys.exit(1 if bad else 0)
EOF
