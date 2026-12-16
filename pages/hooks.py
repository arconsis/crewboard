"""MkDocs hooks for the site.

1. The release notes page: the site gets the page `release-notes.md` with the text of
   CHANGELOG.md of the repo root. There is no copy in docs/; each release updates the page.
2. A link that leaves docs/ becomes a link to the file on GitHub. The Markdown files of docs/
   link to source files, to the skill and to files of the repo root with relative paths. GitHub
   resolves those paths; the built site has no such files. This hook rewrites each of them to
   the file on the default branch. Links inside docs/ stay as they are.
"""
import os
import posixpath
import re

from mkdocs.structure.files import File

REPO = "https://github.com/arconsis/crewboard"
LINK = re.compile(r"(\]\()([^)\s]+)(\))")
NOTES = "release-notes.md"


def on_files(files, config, **kwargs):
    root = os.path.dirname(config["config_file_path"])
    with open(os.path.join(root, "CHANGELOG.md"), encoding="utf-8") as f:
        files.append(File.generated(config, NOTES, content=f.read()))
    return files


def on_page_markdown(markdown, page, **kwargs):
    page_dir = posixpath.dirname("docs/" + page.file.src_uri)
    # The release notes are CHANGELOG.md of the repo root: their relative links start there.
    notes = page.file.src_uri == NOTES
    here = "." if notes else page_dir
    if notes:
        page.edit_url = f"{REPO}/edit/main/CHANGELOG.md"

    def fix(m):
        target = m.group(2)
        if re.match(r"[a-zA-Z][a-zA-Z0-9+.-]*:", target) or target.startswith(("#", "/")):
            return m.group(0)
        path, sep, frag = target.partition("#")
        full = posixpath.normpath(posixpath.join(here, path))
        if full == "docs" or full.startswith("docs/"):
            if not notes:
                return m.group(0)
            return f"{m.group(1)}{posixpath.relpath(full, page_dir)}{sep}{frag}{m.group(3)}"
        if full.startswith(".."):
            return m.group(0)  # outside the repo: not ours to rewrite
        kind = "tree" if path.endswith("/") or "." not in posixpath.basename(full) else "blob"
        return f"{m.group(1)}{REPO}/{kind}/main/{full}{sep}{frag}{m.group(3)}"

    return LINK.sub(fix, markdown)
