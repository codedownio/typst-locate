# typst-locate

Maps between source positions and places on the pages of a Typst document, in both directions. It
is the `--locate` program for [lsp-export-server](https://github.com/codedownio/lsp-export-server)
when that renders with `typst compile -`. It uses the forward and inverse search of the
`typst-ide` crate, the same code behind Typst's web app and tinymist.

Each query compiles the document again, so it has to see the same compiler version, fonts and
packages as the render did. A release of typst-locate is built against one version of Typst, the
one in its `Cargo.toml`, and `typst-locate --typst-version` prints it.

```
typst-locate [--root DIR] [--package-path DIR] [--package-cache-path DIR] [--font-path DIR]... [--ignore-system-fonts] [--ppi N]
```

The flags mean what they do for `typst compile`, and the same `TYPST_*` variables set their
defaults. Packages are only read from those directories, never downloaded. The query comes in the
`RENDER_*` variables described in lsp-export-server's README:

- `forward`: for the text at `RENDER_SOURCE`:`RENDER_LINE`:`RENDER_COLUMN`, the box of the word
  there (when the position is in or just after one), then the position itself as a zero-width box,
  as `page left top width height` lines, on the first page the text appears.
- `inverse`: the `line column file` of the text at `RENDER_X`, `RENDER_Y` on `RENDER_PAGE`.

Lines and columns are one-based, and columns count UTF-16 code units. Points are from the page's
top-left corner, in the output's units: points for PDF and SVG, and pixels for PNG at `--ppi`
(144 by default, as for `typst compile`). The document itself is read from `RENDER_WORK/src/<name>` and given
Typst's id for stdin, as the render gave it.

## Releases

A version is the Typst version it's built against plus a fourth number for typst-locate's own
changes, so 0.15.1.0 is the first release on Typst 0.15.1. It lives in `VERSION`; `Cargo.toml`
carries only the first three parts, as Cargo requires.

Each release has static Linux builds (x86_64 and aarch64) and macOS builds (x86_64 and aarch64),
from `nix build .#grandCombinedGithubArtifacts`.

## License

Apache-2.0. The binary embeds Typst's default fonts and data from typst-assets; see `NOTICE`.
