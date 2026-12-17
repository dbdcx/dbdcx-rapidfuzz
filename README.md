<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="misc/logo/banner-dark-theme.svg">
    <img src="misc/logo/banner-light-theme.svg" alt="dbdcx" width="180">
  </picture>
</p>
<p align="center"><strong>RapidFuzz</strong></p>

---

A [dbdcx](https://github.com/dbdcx/dbdc-extension-sdk) extension for fuzzy string matching, a port of the DuckDB
extension [rapidfuzz](https://github.com/query-farm/rapidfuzz): scalar functions such as
`rapidfuzz_wratio(s1, s2)`, `rapidfuzz_levenshtein_distance(s1, s2)` and `rapidfuzz_extract_one(query, choices)`.
[More](docs/rapidfuzz.md).

```sh
bazel build //:rapidfuzz   # bazel-bin/rapidfuzz.wasm
bazel test //...
```

`dbdcx.yaml` declares the extension. A tag `v<version>` publishes a signed release, with the workflow of the SDK.
