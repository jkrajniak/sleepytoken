# Fonts in `REPORT.pdf`

Noto Sans (regular, bold) and Noto Sans Mono, from
<https://github.com/notofonts/notofonts.github.io> (`fonts/*/unhinted/ttf`), under the SIL Open Font
License 1.1 (`OFL.txt`). They are cut down to Latin, Greek, Cyrillic and common symbols to keep the
binary small:

```sh
uvx --from fonttools pyftsubset NotoSans-Regular.ttf --no-hinting --output-file=out/NotoSans-Regular.ttf \
  --unicodes='U+0000-024F,U+0300-052F,U+1E00-1FFF,U+2000-206F,U+20A0-20CF,U+2100-214F,U+2190-21FF,U+2200-22FF,U+2500-25FF,U+FFFD'
```
