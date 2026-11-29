## What changed
Adds the OFPAY UI/UX concept to `docs/` as LaTeX source (`ofpay-ui-concept.tex`) and a compiled PDF (`ofpay-ui-concept.pdf`, 10 pages). Documentation only. No application code, no real money, bank or mobile-money integrations.

## PRD requirements supported
FR-01 to FR-07 and FR-11 (as listed in the document). Where the document disagrees with `docs/PRD.md`, the PRD wins.

## How it was tested
- Compiled with XeLaTeX (`xelatex docs/ofpay-ui-concept.tex`), 10 pages, no errors.
- Checked the rendered pages against the original PDF. Known differences: Inter is used if Geist is not installed, QR codes are decorative placeholders, and icons are simplified vector drawings.

## AI assistance disclosure
The LaTeX conversion was produced with local AI assistance (Claude). Committed under my own name; I take full responsibility for the content. Human review is requested.

## Checklist
- [x] Based on `master`
- [x] No direct pushes to protected branches
- [x] Matches PRD scope, no real money integrations
- [x] Demonstration steps described
- [x] No Copilot or bot authorship or co-authorship
- [x] No branch deletion requested
- [x] Documentation only; open questions on page 10 still need team confirmation
