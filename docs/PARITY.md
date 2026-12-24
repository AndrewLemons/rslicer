# Parity with OrcaSlicer 2.5.4

## Definition

The canonical reference is the **x86_64 slice** of the official 2.5.4 macOS app (`arch -x86_64`, runs under
Rosetta). On arm64, clang contracts `a*b+c` into fused multiply-adds; on x86_64 it does not, and neither does Rust.

The reference is deterministic: two runs differ only in the timestamp. Its two architectures differ from each
other on 0–3% of G-code lines, normally in the last printed digit. So:

- **Goal:** byte-identical to x86_64 after normalising the timestamp and generator lines.
- **Acceptable:** differences no larger or more frequent than the reference's own arm64-vs-x86_64 differences.
- **Bug:** any other difference (missing or reordered moves, different counts, changed settings).

## What breaks parity, and the rule for each

| Hazard | Rule |
| --- | --- |
| Fused multiply-add | Never use `mul_add` or fast-math in ported code. |
| Float width | `float` is `f32`, `double` is `f64`. Reproduce implicit promotions: `float * double` is computed in `f64`. |
| Eigen expressions | Evaluate in Eigen's coefficient order; watch SSE2 reductions of 4-wide vectors. |
| Float to int | C++ casts truncate, like `as`; `lround`, `floor(x+0.5)`, `rint`, `coord_t(x)` all differ. Port the one used. |
| `std::sort` with ties | libc++ `std::sort` is unstable. Use `rslicer_compat::sort` unless the comparator is a total order. |
| `nth_element`, heaps, `priority_queue` | Use the `rslicer_compat` versions, which reproduce libc++. |
| Iterating `unordered_map`/`set` | If order can reach the output, use the `rslicer_compat` containers (libc++ bucket order). Otherwise any map is fine. |
| Random numbers | Use `rslicer_compat` ports of `mt19937`, distributions and `rand()`. |
| Number formatting | Use `rslicer_compat::fmt` for printf/ostream-style output. |
| Threading | Results must not depend on scheduling. Collect in index order. |
| Coordinates | `Coord = i64`, scaled by `scaling_factor()`: 1e-6, or 1e-5 for beds over 2147 mm. `scale_()` returns a **double**; note where the reference truncates it. |

## Tools

- `cargo parity` — end-to-end comparison over the case corpus.
- `tools/oracle` — C++ probe built from the reference source, for calling individual reference functions and dumping
  per-stage state. The probe is a development tool and is never linked into rslicer.
