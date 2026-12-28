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

## Branching, Commit & Merge Conventions

- **Branch notation:** `<scope>/<#issue-id | None>-<intuitive-short-desc>`
- **Allowed scopes:** `feat`, `fix`, `refactor`, `perf`, `test`, `docs`, `build`, `ci`, `chore`
- **Commit notation:** `<type>: <intuitive-minimal-viable-desc>`
- **Merging:**
  - All changes reach `main` through PRs.
  - Default: squash and merge (PR title in commit format).
  - Fallback: merge commit only for long-lived branches or deliberate step chains.
  - Avoid rebase merging; delete branch after/during merging.
