#!/bin/sh
set -eu
here=$(cd "$(dirname "$0")" && pwd)
revision=a0d6bdcb515a73dbcae72ef6b5d281f18cf5da7d
key=$(cat "$here/studio.patch" "$here/laboratory.patch" | shasum -a 256 | cut -d' ' -f1)
cache="${XDG_CACHE_HOME:-$HOME/.cache}/microduck-studio/simulator"
bundle="$cache/$revision-$key"
mkdir -p "$cache"
if [ ! -d "$bundle" ]; then
    scratch=$(mktemp -d "$cache/build.XXXXXX")
    trap 'rm -rf "$scratch"' EXIT
    GIT_LFS_SKIP_SMUDGE=1 git clone --no-checkout https://huggingface.co/spaces/pollen-robotics/microduck-simulator "$scratch/source"
    cd "$scratch/source"
    GIT_LFS_SKIP_SMUDGE=1 git checkout --detach "$revision"
    git lfs pull
    git apply "$here/studio.patch"
    git apply "$here/laboratory.patch"
    cd app
    npm ci
    node --test test/studio-policy.test.js
    VITE_BASE=./ npm run build
    cp ../LICENSE dist/LICENSE
    python3 -c 'import os,sys; src,dst=sys.argv[1:]; os.rename(src,dst) if not os.path.isdir(dst) else None' dist "$bundle"
fi
mkdir -p "$TRUNK_STAGING_DIR/official-simulator"
cp -R "$bundle/." "$TRUNK_STAGING_DIR/official-simulator/"
cp -R "$here/../ui/fonts" "$TRUNK_STAGING_DIR/official-simulator/"
cp "$here/../ui/pollen.css" "$here/../ui/choice-menu.mjs" "$here/teach-preview.js" "$here/behavior.mjs" "$here/trials.mjs" "$here/laboratory.mjs" "$here/laboratory.css" "$TRUNK_STAGING_DIR/official-simulator/"
python3 - "$TRUNK_STAGING_DIR/official-simulator/index.html" <<'PY'
from pathlib import Path
import re
import sys
page = Path(sys.argv[1])
# The desktop bundle supplies the same OFL font without a network request.
html = re.sub(r'<link\b[^>]*href="https://fonts\.(?:googleapis|gstatic)\.com[^"]*"[^>]*>', '', page.read_text())
html = html.replace('</head>', '<link rel="stylesheet" href="./pollen.css"></head>')
scripts = '<script type="module" src="./teach-preview.js"></script><script type="module" src="./laboratory.mjs"></script>'
page.write_text(html.replace('</body>', scripts + '</body>'))
PY
