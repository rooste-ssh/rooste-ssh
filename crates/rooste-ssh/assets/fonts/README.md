# Fonts

- `IBMPlexSans-Regular.ttf`, `IBMPlexSans-SemiBold.ttf`: the interface font, unmodified, from
  [IBM Plex](https://github.com/IBM/plex) (SIL Open Font License 1.1).
- `phosphor-subset.ttf`: the icons in `src/icons.rs`, from
  [Phosphor](https://github.com/phosphor-icons/web) 2.1.2 (MIT). To add an icon, look up its code
  point in Phosphor's `src/regular/style.css` and run `pyftsubset` on `Phosphor.ttf` with every
  code point in `src/icons.rs`.

The license texts are also in `packaging/about.hbs`, which becomes the notices shipped with
releases.
