# Lithophane Studio (`from-image-to-lithophane`)

A clear, zero-clutter, deterministic, locally running **Image-to-Lithophane (`STL`)** desktop application and CLI written in Pure Rust (`egui` + `wgpu` + `litho-core`).

See [`MASTER_PLAN.md`](./MASTER_PLAN.md) for the complete Audited v2 System Architecture & Engineering Specification.

---

## Workspace Structure

```text
from-image-to-lithophane/
├── MASTER_PLAN.md          # Audited v2 architecture & 4-stage pipeline spec
├── tasks/                  # Chained task envelopes (01 through 06)
├── Cargo.toml              # Rust workspace manifest (Task 01)
└── crates/
    ├── litho-core/         # Pure Rust deterministic image -> optical -> manifold STL engine
    ├── litho-app/          # Single-window Pure Rust desktop GUI (egui + wgpu)
    └── litho-cli/          # Headless CLI & integration test runner
```

---

## Chained Branch Topology

Each task envelope lives on its own local branch chained from its immediate precursor branch:

| Order | Branch Name | Precursor Branch | Task Envelope |
| :--- | :--- | :--- | :--- |
| 0 | `docs/None-master-plan` | *(root)* | [`MASTER_PLAN.md`](./MASTER_PLAN.md) |
| 1 | `build/None-workspace-and-core-types` | `docs/None-master-plan` | [`tasks/01-build-workspace-and-core-types.md`](./tasks/01-build-workspace-and-core-types.md) |
| 2 | `feat/None-image-prep-pipeline` | `build/None-workspace-and-core-types` | [`tasks/02-feat-image-prep-pipeline.md`](./tasks/02-feat-image-prep-pipeline.md) |
| 3 | `feat/None-optical-and-border-engine` | `feat/None-image-prep-pipeline` | [`tasks/03-feat-optical-and-border-engine.md`](./tasks/03-feat-optical-and-border-engine.md) |
| 4 | `feat/None-manifold-mesh-and-stl` | `feat/None-optical-and-border-engine` | [`tasks/04-feat-manifold-mesh-and-stl.md`](./tasks/04-feat-manifold-mesh-and-stl.md) |
| 5 | `feat/None-gpu-viewport-and-gui` | `feat/None-manifold-mesh-and-stl` | [`tasks/05-feat-gpu-viewport-and-gui.md`](./tasks/05-feat-gpu-viewport-and-gui.md) |
| 6 | `test/None-cli-and-manifold-audit` | `feat/None-gpu-viewport-and-gui` | [`tasks/06-test-cli-and-manifold-audit.md`](./tasks/06-test-cli-and-manifold-audit.md) |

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
