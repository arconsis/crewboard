"""MkDocs hook: a link that leaves docs/ becomes a link to the file on GitHub.

The Markdown files of docs/ link to source files, to the skill and to files of the repo root
with relative paths. GitHub resolves those paths; the built site has no such files. This hook
rewrites each of them to the file on the default branch. Links inside docs/ stay as they are.
"""
import posixpath
import re

REPO = "https://github.com/arconsis/crewboard"
LINK = re.compile(r"(\]\()([^)\s]+)(\))")


def on_page_markdown(markdown, page, **kwargs):
    here = posixpath.dirname("docs/" + page.file.src_uri)

    def fix(m):
        target = m.group(2)
        if re.match(r"[a-zA-Z][a-zA-Z0-9+.-]*:", target) or target.startswith(("#", "/")):
            return m.group(0)
        path, sep, frag = target.partition("#")
        full = posixpath.normpath(posixpath.join(here, path))
        if full == "docs" or full.startswith("docs/"):
            return m.group(0)
        if full.startswith(".."):
            return m.group(0)  # outside the repo: not ours to rewrite
        kind = "tree" if path.endswith("/") or "." not in posixpath.basename(full) else "blob"
        return f"{m.group(1)}{REPO}/{kind}/main/{full}{sep}{frag}{m.group(3)}"

    return LINK.sub(fix, markdown)
