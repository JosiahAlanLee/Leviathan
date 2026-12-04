| Scope / graph | Hz / block | Mean µs before → after | P99 µs before → after | Max µs before → after | Over budget before → after | No heap operations |
|---|---:|---:|---:|---:|---:|---|
| callback / disabled | 48000 / 64 | 73.13 → 71.11 | 122.44 → 123.95 | 7113.18 → 1362.49 | 14 → 1 | unmeasured |
| callback / disabled | 48000 / 128 | 140.60 → 143.42 | 171.78 → 212.09 | 251.79 → 1779.60 | 0 → 0 | unmeasured |
| callback / disabled | 48000 / 256 | 290.42 → 300.55 | 445.35 → 538.23 | 1809.42 → 2678.15 | 0 → 0 | unmeasured |
| callback / two_seance_4096_2freeze_scramble_bridge | 48000 / 64 | 179.88 → 150.15 | 1544.88 → 1056.67 | 6412.82 → 1615.12 | 266 → 4 | unmeasured |
| callback / two_seance_4096_2freeze_scramble_bridge | 48000 / 128 | 363.31 → 299.38 | 1771.02 → 1205.58 | 4566.95 → 2309.30 | 12 → 0 | unmeasured |
| callback / two_seance_4096_2freeze_scramble_bridge | 48000 / 256 | 674.42 → 602.26 | 1721.37 → 1432.81 | 2089.46 → 1626.20 | 0 → 0 | unmeasured |
