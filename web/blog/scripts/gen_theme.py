"""Copy the docs site's stylesheets and fonts into the built blog (#1240).

The blog wears the docs site's theme, and the theme is three things: the
override templates, which `mkdocs.yml` reaches by path (`custom_dir`), and the
token bundle plus the Material mapping, which it cannot. `extra_css` resolves
inside this project's own `docs_dir`, so the sheets have to be IN the build.

Copied at build time rather than committed here for the reason
`../docs-site/scripts/gen_brand.py` gives for the mark: a second committed copy
is a thing that goes stale silently. `tokens.css` is regenerated from the shared
layer and gated against it (`npm run check:docs-tokens`), and that gate reads
the docs site's copy only, so a copy here would drift past it.

The fonts travel with the sheets because `tokens.css` names them by relative
URL (`../fonts/…`). A missing source fails the build rather than shipping a
page in fallback faces.
"""

from __future__ import annotations

from pathlib import Path

import mkdocs_gen_files

# web/blog/scripts/gen_theme.py -> web/docs-site/docs
_DOCS = Path(__file__).resolve().parents[2] / "docs-site" / "docs"

_SHEETS = ["stylesheets/tokens.css", "stylesheets/laterite.css"]
_FONTS = [f"fonts/{p.name}" for p in sorted((_DOCS / "fonts").glob("*.woff*"))]
if not _FONTS:
    raise FileNotFoundError(f"no fonts under {_DOCS / 'fonts'}; tokens.css names them")

for rel in [*_SHEETS, *_FONTS]:
    src = _DOCS / rel
    if not src.is_file():
        raise FileNotFoundError(
            f"theme file {src} is missing. mkdocs.yml's extra_css names the "
            f"stylesheets, and tokens.css names the fonts; a missing source "
            f"would render the blog unstyled rather than fail the build."
        )
    with mkdocs_gen_files.open(rel, "wb") as fd:
        fd.write(src.read_bytes())
