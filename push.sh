#!/usr/bin/env bash
# Run from the root of your local clone of Tazorx7/OFPAY, with this folder's docs/ copied alongside.
# Usage: ./push.sh /path/to/ofpay-pr
set -euo pipefail
SRC="${1:?path to ofpay-pr folder}"
BRANCH="feature/a/ui-concept-latex"   # feature/<workstream>/<shortname>, created from master
git checkout master && git pull
git checkout -b "$BRANCH"
mkdir -p docs
cp "$SRC/docs/ofpay-ui-concept.tex" "$SRC/docs/ofpay-ui-concept.pdf" docs/
git add docs/ofpay-ui-concept.tex docs/ofpay-ui-concept.pdf
git commit -m "docs: add OFPAY UI/UX concept (LaTeX source and PDF)"   # no Co-authored-by trailer
git push -u origin "$BRANCH"
echo "Now open a PR into master (not main) using PR_DESCRIPTION.md, and request a code-owner review."
