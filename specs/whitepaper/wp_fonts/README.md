# Sora Egyptian Cover

The whitepaper loads `Sora-Regular.ttf` and `Sora-Bold.ttf` by filename through
`fontspec`. The menu name **Sora Egyptian Cover** keeps the static faces
separate from the Sora Egyptian variable fonts. Both retain Sora 2.000’s English
letterforms and line metrics. The cover uses the Sora 2.100 asterisk and
capital sharp S and centers four math operators on the plus sign’s width.
Stylistic set 1 includes the original split asterisk. Applications handle
discretionary hyphens. The fonts omit old per-glyph hints and use the
variable family’s smart dropout control.

The generator names signs and alternates in OpenType `post` format 2,
joins intersecting contours and aligns long horizontal strokes across weights
for FreeType 2.12. Mirrored signs have their own outlines. Stacked signs
use positive scaling.

The two faces include 1,072 Egyptian hieroglyphs, 3,995 Extended-A signs,
Egyptological transliteration, editorial brackets and the 146 standardized
Egyptian variation sequences. Enter Unicode signs such as `𓋹𓅓𓇳𓂀`. Shaping
requires an application that enables Egyptian OpenType features. Keep tracking
at zero. Try `𓀀𓐰𓉐` and `𓇓𓐱𓆤𓐰𓏏𓐱𓏏` for vertical and mixed groups. In either
reading direction, `𓐷𓀀𓐰𓉐𓐸𓐱𓅓` places the pair beside the owl in one cell.

Use the Sora project’s `sources/egyptian_typeset.py` SVG exporter for nested
groups, fitted insertions and connected enclosures. Ordinary application
text layout cannot express every arrangement. Proof the intended size and
reading direction before printing.

## Sources and regeneration

- [Sora 2.000](https://github.com/sora-xor/sora-font/tree/7f9a9c5d0ccd1c099cfac420aa27133df1c5fdc4/fonts/ttf)
  supplies the English outlines and metrics.
- [Sora 2.100](https://github.com/sora-xor/sora-font/tree/c00c43e1cc5fa4a69c316f58daf2867e97f1fa5a/fonts/ttf)
  supplies the two corrected glyphs.
- The Sora Egyptian extension combines original geometric signs and birds
  with outlines adapted from [UniHieroglyphica 19.000](https://github.com/thesaurus-linguae-aegyptiae/unihieroglyphica/tree/9375eba4e2b626658e57e3a526118b8225c0581e)
  by Michel Suignard and contributors. See [OFL.txt](OFL.txt).
- The rotation data comes from [Unicode 18](https://www.unicode.org/Public/18.0.0/ucd/StandardizedVariants.txt).
  See [Unicode-LICENSE.txt](Unicode-LICENSE.txt).

Maintainers can rebuild these two faces from a Sora checkout containing the
extension and both pinned Sora revisions. The whitepaper build uses the local
fonts directly.

```sh
python sources/build_egyptian.py --cover .build/cover
python sources/check_egyptian.py .build/cover/Sora-*.ttf
python sources/check_egyptian_cover.py .build/cover/Sora-*.ttf
python sources/check_egyptian_freetype.py .build/cover/Sora-*.ttf --sizes 16 32 64 128 256 512
python sources/check_egyptian_freetype.py .build/cover/Sora-*.ttf --default-hinting --sizes 16 32 64 128 256 512
python sources/check_egyptian_freetype.py .build/cover/Sora-*.ttf --sizes 768 1024 2048 4096
python sources/check_egyptian_freetype.py .build/cover/Sora-*.ttf --mirrored --sizes 768 1024 2048 4096
fontbakery check-universal --skip-network --error-code-on FAIL --json .build/cover.json .build/cover/Sora-*.ttf
python sources/check_egyptian_reports.py .build/cover.json .build/cover
```

Both complete TTFs exceed FontBakery’s 1 MiB size advisory. Retain the full
fonts here so groups can span the entire repertoire. Replace both checked
TTFs together and keep the accompanying licenses.
