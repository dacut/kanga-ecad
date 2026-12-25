# Newstroke glyphs

`newstroke.txt` holds the glyphs of Newstroke, the stroke font designed for KiCad by Vladimir
Uryvaev, with kana, CJK symbols, and half- and full-width forms contributed to KiCad later.

## License

The glyphs are released under [CC0 1.0](https://creativecommons.org/publicdomain/zero/1.0/), both by
[the font's author](https://vovanium.ru/sledy/newstroke/en) and in the `README.txt` next to the
sources, `tools/newstroke` in KiCad's repository.

`newstroke.txt` is generated from those sources (the `.kicad_sym` files and `charlist.txt`) by
[our own program](../tests/newstroke/generate.rs). It is not made from KiCad's `newstroke_font.cpp`,
which is under the GPL.

KiCad's Chinese ideographs (the `CJK_wide_*.kicad_sym` files, U+4E00 to U+9FEF) are left out. They
come from [chinese-hershey-font](https://github.com/LingDong-/chinese-hershey-font), which derives
them from Adobe's Source Han Sans, so they are under the
[SIL Open Font License 1.1](https://openfontlicense.org/) rather than CC0.

## Format

Each line is a code point in hexadecimal, a space, and the shape in the format of the Hershey fonts:
pairs of characters, each standing for the number of places it comes after `R` in ASCII.

- The first pair is the glyph's left and right edges.
- Each following pair is the *x* and *y* of a point, joined to the one before it by a line. *y*
  points down, and letters stand on 9.
- A space and `R` lift the pen.

Capital letters are 21 units high. Two kinds of characters are left out, being the same for all:
those that KiCad draws as a box, and empty ones from U+9000 on.

## Updating

With a KiCad checkout next to this repository, or `KICAD_SOURCE_DIR` set to one:

```sh
UPDATE_NEWSTROKE=1 cargo test -p kanga-stroke-font --test newstroke
```

Check that the license of the sources has not changed first, and that new glyphs do not come from
another font.
