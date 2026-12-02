#!/bin/bash
# pages/build.sh - build the GitHub Pages site into _site/.
#   _site/index.html   the landing page (pages/landing/)
#   _site/docs/        the documentation (MkDocs Material, from docs/)
#   _site/media/       the chapter files of the explainer video and the short videos, only when PAGES_MEDIA_DIR names
#                      a directory with them (the workflow downloads them from a release)
# Needs: mkdocs with the packages of pages/requirements.txt on PATH.
set -euo pipefail
cd "$(dirname "$0")/.."
rm -rf _site
mkdocs build --quiet
cp -R pages/landing/. _site/
if [ -n "${PAGES_MEDIA_DIR:-}" ]; then
  mkdir -p _site/media
  cp "$PAGES_MEDIA_DIR"/*.mp4 _site/media/
fi
# GitHub Pages must not run Jekyll over the built files.
touch _site/.nojekyll
echo "pages: built _site ($(find _site -type f | wc -l | tr -d ' ') files)"
