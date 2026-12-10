# website/

The public documentation site, built with [mdBook](https://rust-lang.github.io/mdBook/) and published at
[godspeedhq.github.io/godspeed-os](https://godspeedhq.github.io/godspeed-os/), with the rustdoc of `godspeed` (the
standard library) and `godspeed-sdk` under `/api`.

## The rule: the site owns almost no content

It is a derived view of the repository (Commandment III). Nearly every page in `src/` is a two-line
`{{#include ../../<file>}}` stub of a real file: `CLAUDE.md`, `COMMANDMENTS.md`, `GLOSSARY.md`, `CONTRIBUTING.md`,
`milestones/ALMANAC.md`, the `docs/` notes, the utility specifications. **Never paste content into a stub; fix the
source.** The few pages written for the site (`introduction.md`, `gallery.md`, `services.md`, `utilities.md`,
`stdlib.md`, and `SUMMARY.md` for navigation) are checked against the repository by `scripts/site_check.py` on every
`osdev build`.

## Build and preview

```bash
cargo install mdbook --version 0.4.40   # once; Python is needed too, for the preprocessors
bash website/sync.sh                    # the whole site, book and /api, into website/book/
cd website && mdbook serve              # the book alone, live at http://localhost:3000
```

`sync.sh` is exactly what `.github/workflows/pages.yml` runs. That workflow deploys to GitHub Pages on a push to
`main` touching the site, a source doc or the library crates; the repository's Pages source must be set to
"GitHub Actions".

## The pieces

- `link-fixup.py` - an mdBook preprocessor that rewrites repo-relative links in included files: a link to a file
  that is a book page becomes that page, any other becomes a GitHub URL (`GODSPEED_REPO_URL` overrides the base).
- `glossary-abbr.py` and `gs-abbr.css` - link each glossary acronym to its entry with a hover definition, reading
  the terms from `GLOSSARY.md`.
- `capture/` - `fb_shot.py` boots `build/os.img` in QEMU and saves the framebuffer as PNG; `fb_capture.py` also
  drives the shell over serial to reach a state first. Results go in `src/images/` for the gallery.
