# The GitHub Pages site

The site at <https://arconsis.github.io/crewboard/> has four parts:

| Part | Source | Where it is on the site |
|---|---|---|
| Landing page | `pages/landing/` (one HTML file and the poster image; the logo is in `pages/theme/assets/`) | `/` |
| Documentation | the Markdown files of [`docs/`](../docs/README.md), built by MkDocs Material ([`mkdocs.yml`](../mkdocs.yml)) | `/docs/` |
| Release notes | [`CHANGELOG.md`](../CHANGELOG.md) of the repo root, added by the hook [`hooks.py`](hooks.py) | `/docs/release-notes/` |
| Videos | 16 files, assets of one release: the 14 chapter files of the explainer and the 2 short videos | `/media/` |

The workflow [`pages.yml`](../.github/workflows/pages.yml) builds and deploys the site on each
push to `main` that changes one of these sources, so a release updates the release notes page. A pull request only builds.

## Build it on your machine

```sh
python3 -m venv /tmp/pages-venv
/tmp/pages-venv/bin/pip install --require-hashes -r pages/requirements.txt
PATH=/tmp/pages-venv/bin:$PATH pages/build.sh
python3 -m http.server 8765 --directory _site
```

Open <http://localhost:8765/>. Without the chapter files the page says that the video is not
there. To see the videos, set `PAGES_MEDIA_DIR` to a directory with the 16 files before the build.

## Rules

- **`docs/` stays plain Markdown.** GitHub and the site show the same files. Write no syntax
  that only MkDocs understands.
- **A link that leaves `docs/`** (to a source file, to the skill) works on GitHub as it is. The
  hook [`hooks.py`](hooks.py) turns it into a link to the file on GitHub for the site.
- **A new page** needs one line in the `nav` of `mkdocs.yml`. The build prints a page that the
  `nav` does not list.
- **The landing page loads only its own files:** no web fonts, no scripts from other hosts.
- **The theme files** (the arconsis logo and `extra.css`) live in `pages/theme/`, the `custom_dir`
  of MkDocs, not in `docs/`. The landing page uses the same logo file from `docs/assets/`.

## A new cut of the video

The chapter files are not in the repo. They are the assets of the release that `MEDIA_TAG` in
`pages.yml` names.

1. Make a new release with a new tag (`explainer-media-2`) and upload the 16 files: the 14
   chapter files (`S00Title.mp4` to `S12Outro.mp4`; chapter 7 has two files, `S07Verify.mp4` and
   `S07Together.mp4`) and the 2 short videos (`short-for-decision-makers.mp4`,
   `short-for-developers.mp4`). The workflow checks that it downloads 16 files.
2. Set `MEDIA_TAG` in `pages.yml` to the new tag.
3. Update the chapter list `CH` in `pages/landing/index.html` when a title or a length changed.
   The page counts 13 chapters: the title (0) and the outro (12) are not counted, and the second
   file of chapter 7 has the label 7b.
4. Update the caption under the videos on the landing page: the version that the videos show,
   and what changed since.

## The Python packages

`requirements.txt` is made from `requirements.in`, with a hash for each package:

```sh
uv pip compile --universal --generate-hashes --python-version 3.12 pages/requirements.in -o pages/requirements.txt
```
