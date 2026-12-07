# Shared fixture generation

`scripts/make-pdf-fixtures.py <Protocol checkout>` writes deterministic PDF extraction fixtures
into that checkout, in the directory its extraction table
(`specs/src/smelter/extraction-cases.json`) names as its `fixtures`. Name the Protocol checkout
you will commit them in. `scripts/make-legible-scan.py` writes a raster PDF to
a supplied output path; the Smelter cases and end-to-end tests share its content.
Executable tools live here; their declarative fixtures remain with the specification.
