# UI icons

Lucide icons (ISC licence, `LICENSE`), from `lucide-static` 1.85.0 on npm, fetched on 2026-12-02 from `https://unpkg.com/lucide-static@1.85.0/icons/<name>.svg` (`search.svg` on 2026-12-04, same address).

The only change is a stroke width of 1.75 instead of 2, the design system's icon weight (`design-system/components/core/Icon.prompt.md`). The files contain only `path`, `circle`, `rect`, `line` and `polyline` elements, drawn in `currentColor`; the app colours them for the theme. They are embedded in the binary by `src/gui/icons.rs`.
