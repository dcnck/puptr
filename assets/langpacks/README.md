# Compact Language Packs (`PUPTRLP1`)

Compact character n-gram language models (1–5 grams) used by `puptr-core`
for fast offline language detection (6–65 KB gzipped per language, ~3.1 MB
for all 63 languages combined).

Only `ru`, `en`, and `uk` (~180 KB total) are embedded in `puptr`; the
remaining 60 packs can be installed or removed on demand from Settings or
copied into `langpacks/` for air-gapped environments.

## Provenance & License

The n-gram conditional probability distributions in these `.lp` files are
distilled from the Apache-2.0 language models of
[`lingua-rs`](https://github.com/pemistahl/lingua-rs) (Copyright © 2020-present
Peter M. Stahl), licensed under the Apache License, Version 2.0.
