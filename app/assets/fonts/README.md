# Fonts

`Inter-Regular.ttf` and `Inter-SemiBold.ttf` are from
[Inter 4.1](https://github.com/rsms/inter/releases/tag/v4.1)
(`extras/ttf/`), licensed under the SIL Open Font License 1.1
(see `Inter-LICENSE.txt`).

They were subset to drop Inter's private-use-area glyphs (U+E000–U+F8FF),
which would otherwise shadow the Phosphor icon font used by the app:

```sh
pyftsubset Inter-Regular.ttf --unicodes="U+0000-DFFF,U+F900-FFFF" \
  --layout-features='*' --name-IDs='*' --notdef-outline \
  --output-file=Inter-Regular.ttf
```
