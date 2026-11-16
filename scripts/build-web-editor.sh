#!/usr/bin/env bash
# Builds the web client's page editor (D57): CodeMirror 6 and crates/lazy-web/editor/src/editor.js,
# bundled into crates/lazy-web/static/editor.js, which is committed so building the web client
# (scripts/build-web.sh) needs no Node. Run it after changing the editor or its pinned versions
# (crates/lazy-web/editor/package.json); needs Node and npm.
set -euo pipefail
cd "$(dirname "$0")/../crates/lazy-web/editor"
# Exact versions from the lock file; no install scripts run.
npm ci --no-audit --no-fund --ignore-scripts
./node_modules/.bin/esbuild src/editor.js --bundle --format=esm --minify --target=es2020 \
  --legal-comments=eof --alias:style-mod=./src/style-mod.js \
  --outfile=../static/editor.js
echo "editor built: $(du -h ../static/editor.js | cut -f1)"
