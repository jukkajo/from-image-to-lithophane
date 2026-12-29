# Lithophane Studio (`from-image-to-lithophane`)

A clear, zero-clutter, deterministic, locally running **Image-to-Lithophane (`STL`)** desktop application and CLI written in Pure Rust (`egui` + `wgpu` + `litho-core`).

See [`MASTER_PLAN.md`](./MASTER_PLAN.md) for the complete Audited v2 System Architecture & Engineering Specification.

---

## Workspace Structure

```text
from-image-to-lithophane/
├── MASTER_PLAN.md          # Audited v2 architecture & 4-stage pipeline spec
├── tasks/                  # Implementation task specifications
├── Cargo.toml              # Rust workspace manifest
└── crates/
    ├── litho-core/         # Pure Rust deterministic image -> optical -> manifold STL engine
    ├── litho-app/          # Single-window Pure Rust desktop GUI (egui + wgpu)
    └── litho-cli/          # Headless CLI & integration test runner
```

---

## Getting Started

### Prerequisites
- Stable Rust toolchain (`rustfmt` and `clippy` components for lint/format checks).
- GPU driver with Vulkan, Metal, or DX12 support when running the `litho-app` desktop viewport.

### Desktop GUI (`litho-app`)
```bash
cargo run --release -p litho-app
```
Drop a PNG, JPEG, or WebP image into the viewport (or click **Open Image**) to preview with the 3000K/6000K backlit subsurface shader and export a verified binary `.stl`.

### Headless CLI (`litho-cli`)
```bash
cargo run --release -p litho-cli -- convert input.png -o lithophane.stl
```
Common options (run `--help` for all flags):
- `--width <MM>` (default `120.0`), `--height <MM>` (preserves aspect ratio if omitted)
- `--px-per-mm <VAL>` (default `6.0`)
- `--shape <flat|arc|cylinder>` (default `arc`), `--angle <DEG>` (default `60.0`), `--radius <MM>`
- `--border <framed|pedestal|frameless>` (default `framed`), `--border-width <MM>` (default `3.0`)
- `--t-min <MM>` (default `0.8`), `--t-max <MM>` (default `3.0`), `--mu <VAL>` (default `1.5`)
- `--no-clahe`, `--invert`

---

## Testing & Quality Checks

Run the exact CI checks locally:
```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --locked
```

Run the 27-permutation manifold topology audit, raw binary STL re-parse check, and `< 150 ms` (`120×90 mm @ 6 px/mm`) release benchmark:
```bash
cargo test --release --locked -p litho-core --test manifold_audit -- --nocapture
```

---

## Branching, Commit & Merge Conventions

- **Branch notation:** `<scope>/<#issue-id | None>-<intuitive-short-desc>`
- **Allowed scopes:** `feat`, `fix`, `refactor`, `perf`, `test`, `docs`, `build`, `ci`, `chore`
- **Commit notation:** `<type>: <intuitive-minimal-viable-desc>`
- **Merging:**
  - All changes reach `main` through PRs.
  - Default: squash and merge (PR title in commit format).
  - Fallback: merge commit only for long-lived branches or deliberate step chains.
  - Avoid rebase merging; delete branch after/during merging.
