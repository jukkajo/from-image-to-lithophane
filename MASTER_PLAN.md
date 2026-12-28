# Master Plan: Lithophane Studio (`from-image-to-lithophane`)

**Architecture Version:** Audited v2  
**Target Stack:** Pure Rust (`litho-core`, `eframe`/`egui` + `wgpu`, `litho-cli`)  
**Runtime Model:** 100% offline, single native executable, deterministic & manifold-by-construction

---

## 1. Executive Summary & Design Invariants

Existing image-to-STL converters routinely fail due to boolean CSG cracks, collinear T-junctions, 1 GB+ over-tessellated exports, zero-thickness pinholes, and cluttered interfaces exposing dozens of redundant settings. **Lithophane Studio** eliminates these failures through five non-negotiable architectural invariants:

1. **Manifold-by-Construction Topology:** Never perform boolean CSG on a heightfield. Construct a single closed, watertight 2-manifold indexed mesh with strict outward counter-clockwise (CCW) winding and bit-exact shared vertices.
2. **Physical Resolution Clamping:** Resample inputs to physical printer resolution ($5\text{–}8\text{ px/mm}$, default $6\text{ px/mm} \approx 0.167\text{ mm}$ pitch) before meshing so a $120 \times 90\text{ mm}$ lithophane produces a slicer-friendly $\sim 778\text{k}$-triangle ($\sim 37\text{ MB}$) binary STL in $< 150\text{ ms}$.
3. **True Beer–Lambert Optical Physics:** Convert sRGB $\to$ linear RGB $\to$ Rec. 709 luminance $Y$ $\to$ CIE $L^*$ perceptual lightness, then invert exponential light attenuation through plastic parameterized by material attenuation $\mu$ ($\text{mm}^{-1}$).
4. **Print-Safe Structural Guardrails:** Enforce $t_{\min} \ge 0.4\text{ mm}$ (default $0.8\text{ mm}$), edge-preserving denoising against 1-px spikes, physical-millimeter padded frames/chamfers, and a mandatory bed-adhesion lip even in frameless mode.
5. **Zero-Clutter Progressive Disclosure UX:** Single-window, 2-pane interface exposing only 5 core controls (Image/Tone, Shape, Dimensions, Thickness, Border/Stand) alongside a real-time **3000K/6000K Backlit Subsurface Shader** viewport backed by zero-copy `wgpu` buffers.

---

## 2. Audit Findings & Architectural Remediations Matrix (F-01 through F-10)

| ID | Severity | Subsystem | Audit Finding | Mandatory Remediation |
| :--- | :--- | :--- | :--- | :--- |
| **F-01** | **CRITICAL** | Mesh Topology | Naive 2-triangle flat back quad creates collinear **T-junctions** along all 4 side skirts. | **Center-Vertex Perimeter Fan** on the flat back plane connecting $(W/2, H/2, 0)$ to every boundary skirt vertex at $z=0$ (99.6% reduction, 0 T-junctions). |
| **F-02** | **CRITICAL** | Mesh Topology | Heightmap `[Loop]` hanging holes pinch front/back grids to zero thickness, breaking manifoldness. | Remove heightmap holes; support heightfield-native **Framed**, **PedestalBase**, and **Frameless** structural borders (all strictly Genus-0/1). |
| **F-03** | **HIGH** | Mesh Topology | Cylinder seam at $\theta = \pm\pi$ computed via `f32::sin/cos` produces floating-point cracks in binary STL. | Build **indexed vertex table** first; wrap cylinder column $N_x - 1 \to 0$ by **vertex index** (`(i + 1) % Nx`), never recomputing trig at $+\pi$. |
| **F-04** | **HIGH** | Verification | Checking Euler $\chi = V - E + F$ on grid counts misses coordinate cracks in unindexed STL output. | Run a **Bit-Exact Half-Edge Parity Check** on the emitted STL triangle soup + signed volume $V > 0$ + non-degenerate area $> 10^{-9}\text{ mm}^2$. |
| **F-05** | **HIGH** | UI / IPC Perf | Passing $35\text{ MB}$ meshes across a webview IPC bridge stalls slider interactivity below 10 FPS. | Use **Pure Rust (`eframe`/`egui` + `wgpu`)** so heightfield updates upload directly to GPU buffers in the same address space (`< 8 ms`). |
| **F-06** | **MEDIUM** | Optical Physics | Power-law gamma $t = t_{\max} - Y^{1/\gamma}(t_{\max}-t_{\min})$ is not Beer–Lambert exponential attenuation. | Use true logarithmic **Beer–Lambert inversion** parameterized by $\mu$ ($\text{mm}^{-1}$) with Taylor fallback as $\mu \to 0$. |
| **F-07** | **MEDIUM** | Optical Physics | Applying Rec. 709 directly to gamma-encoded sRGB bytes skews midtone response. | Decode sRGB bytes via 256-entry linear LUT $\to$ Rec. 709 $Y$ $\to$ **CIE $L^*$** perceptual lightness prior to optical inversion. |
| **F-08** | **MEDIUM** | Printability | Frameless mode with bright bottom pixels ($t_{\min} = 0.8\text{ mm}$) creates a knife-edge bed footprint. | Enforce a mandatory **$1.2\text{ mm}$ bottom bed-adhesion lip** at $t = t_{\max}$ even when side/top borders are disabled. |
| **F-09** | **MEDIUM** | Geometry | Defining borders in pixels couples border width to mesh DPI and crops outer photo pixels. | Define $w_{\text{frame}}$ and $w_{\text{ramp}}$ in **physical millimeters** and pad them around the resampled image area. |
| **F-10** | **LOW** | Compute Cache | Re-running Lanczos3 + CLAHE + Bilateral filtering on thickness/curve drags wastes $50\text{–}80\text{ ms}$/frame. | Cache Stage 1 normalized `Arc<PerceptualGrid>` behind a **Stage-1 Dirty-Flag Key**. |

---

## 3. 4-Stage Deterministic Pipeline Specification

```mermaid
flowchart TD
    subgraph S1["Stage 1: Cached Image Pre-Processor"]
        A["Raw Image\n(PNG/JPG/WebP/HEIC)"] --> B["EXIF Orient + sRGB LUT\n-> Rec.709 Y -> CIE L*"]
        B --> C["Optional CLAHE +\n3x3 Bilateral Denoise"]
        C --> D["Lanczos3 Resample\nNx x Ny @ px/mm"]
    end

    subgraph S2["Stage 2: Optical & Border Engine"]
        D --> E["Beer-Lambert Inversion\nt(L) in [t_min, t_max]"]
        E --> F["Physical mm Padding\n(Frame / Pedestal / Lip + Ramp)"]
    end

    subgraph S3["Stage 3: Manifold Mesh Engine"]
        F --> G["Indexed Projector\n(Flat / Arc / Cylinder)"]
        G --> H["Watertight Stitcher\n(Front + Center-Fan/Inner Back + Skirts)"]
    end

    subgraph S4["Stage 4: GPU Preview & STL Streamer"]
        H --> I["wgpu Buffer Upload\n(Backlit Subsurface WGSL)"]
        H --> J["Half-Edge & Volume Verifier\n-> 64KB Buffered Binary STL"]
    end
```

### Stage 1: Image Ingestion & Perceptual Grid (`litho-core`)
1. **sRGB to Linear & CIE $L^*$:**
   Convert each 8-bit sRGB channel $c \in [0, 1]$ via standard sRGB transfer function to linear RGB, compute Rec. 709 luminance:
   $$Y = 0.2126 R_{\text{lin}} + 0.7152 G_{\text{lin}} + 0.0722 B_{\text{lin}}$$
   Convert $Y \in [0, 1]$ to normalized CIE perceptual lightness $L \in [0, 1]$:
   $$L = \begin{cases} 9.033 Y & Y \le 0.008856 \\ 1.16 Y^{1/3} - 0.16 & Y > 0.008856 \end{cases}$$
2. **Adaptive Contrast & Spike Suppression:**
   - Optional **CLAHE** (Contrast Limited Adaptive Histogram Equalization) with user contrast adjustment.
   - $3 \times 3$ edge-preserving **Bilateral Filter** so JPEG compression spikes do not create fragile plastic needles.
3. **Physical Grid Clamping:**
   $$N_x = \text{round}(W_{\text{img\_mm}} \cdot r_{\text{px/mm}}), \quad N_y = \text{round}(H_{\text{img\_mm}} \cdot r_{\text{px/mm}})$$
   Resample using **Lanczos3** and cache as `Arc<PerceptualGrid>` keyed on `(image_hash, Nx, Ny, clahe_enabled, contrast_bits, denoise_bits)`.

### Stage 2: Beer–Lambert Optical Transfer & Physical Borders
1. **Beer–Lambert Thickness Inversion:**
   Given attenuation coefficient $\mu$ (default $1.5\text{ mm}^{-1}$ for white PLA) and clamped bounds $t_{\min} \ge 0.4\text{ mm}$, $t_{\max} > t_{\min}$:
   $$T_{\min} = e^{-\mu t_{\max}}, \quad T_{\max} = e^{-\mu t_{\min}}$$
   $$T(L) = T_{\min} + L \cdot (T_{\max} - T_{\min})$$
   $$t(L) = -\frac{1}{\mu} \ln\big(T(L)\big)$$
   When $\mu < 10^{-4}$, fall back smoothly to linear interpolation $t(L) = t_{\max} - L(t_{\max} - t_{\min})$.
2. **Physical Millimeter Border Padding:**
   Convert $w_{\text{frame}}$ and $w_{\text{ramp}}$ to grid cells $k_x, k_y$ using $r_{\text{px/mm}}$ and pad *outside* the resampled image grid so no user pixels are overwritten:
   - `Framed`: Perimeter at $t_{\max}$ with inward linear chamfer ramp over $w_{\text{ramp}}$.
   - `PedestalBase`: Framed border plus thickened bottom pedestal ($t = \max(t_{\max}, 4.0\text{ mm})$ over bottom $3.0\text{ mm}$) for unassisted vertical printing and desk stability.
   - `Frameless`: Zero side/top border, mandatory $1.2\text{ mm}$ bottom bed-adhesion lip at $t_{\max}$.

### Stage 3: Manifold-by-Construction Indexed Mesh Engine
Construct `positions: Vec<[f32; 3]>` first, then `indices: Vec<[u32; 3]>`:
- **Flat Mode:**
  - Front grid: $N_x \times N_y$ vertices at $(x_i, y_j, t_{i,j})$.
  - Back perimeter loop: $2(N_x - 1) + 2(N_y - 1)$ boundary vertices at $z = 0$, plus **1 center vertex** at $(W_{\text{total}}/2, H_{\text{total}}/2, 0)$ forming a watertight **Center-Vertex Perimeter Fan** (0 T-junctions).
  - 4 Side Skirts: connect front boundary edges to back perimeter edges.
- **Arc Mode ($\theta_{\text{span}}$, $R_{\text{inner}} > t_{\max}$):**
  - $\theta_i = \left(\frac{i}{N_x - 1} - 0.5\right)\theta_{\text{span}}$
  - $V_B(i, j) = (R \sin\theta_i, y_j, R \cos\theta_i)$, $V_F(i, j) = ((R + t_{i,j})\sin\theta_i, y_j, (R + t_{i,j})\cos\theta_i)$
  - Full $N_x \times N_y$ inner back grid + 4 side skirts.
- **Cylinder Mode ($R_{\text{inner}} > t_{\max}$):**
  - $N_x$ columns covering $\theta_i = \frac{2\pi i}{N_x}$ for $i \in [0, N_x - 1]$.
  - Column $N_x - 1$ stitches directly to column $0$ via `next_i = (i + 1) % Nx` (bit-exact seam, genus-1 closed tube, top/bottom annular skirts only).

### Stage 4: Pre-Flight Manifold Verification & Binary STL Output
Before finalizing export, assert all 4 invariants on the emitted triangle list:
1. **Bit-Exact Half-Edge Parity:** Every directed edge $(u, v)$ (using quantized bit-exact `f32` keys) pairs with exactly one opposite directed edge $(v, u)$ (0 boundary edges, 0 non-manifold edges).
2. **Positive Signed Volume:** $V = \frac{1}{6} \sum \det(v_0, v_1, v_2) > 0$ (outward normals verified).
3. **Non-Degenerate Triangles:** $\|(v_1 - v_0) \times (v_2 - v_0)\| > 10^{-9}\text{ mm}^2$ for every triangle; finite coordinates only (`!is_nan() && !is_infinite()`).
4. **Exact Binary STL Size:** $84 + 50 \times N_{\text{triangles}}$ bytes streamed through a $64\text{ KB}$ `BufWriter`.

---

## 4. Chained Branch Topology & Task Envelope Index

Every implementation unit is specified as a self-contained task envelope committed onto its own branch, chained sequentially from the preceding branch:

```text
docs/None-master-plan
 └── build/None-workspace-and-core-types      [tasks/01-build-workspace-and-core-types.md]
      └── feat/None-image-prep-pipeline       [tasks/02-feat-image-prep-pipeline.md]
           └── feat/None-optical-and-border-engine  [tasks/03-feat-optical-and-border-engine.md]
                └── feat/None-manifold-mesh-and-stl [tasks/04-feat-manifold-mesh-and-stl.md]
                     └── feat/None-gpu-viewport-and-gui [tasks/05-feat-gpu-viewport-and-gui.md]
                          └── test/None-cli-and-manifold-audit [tasks/06-test-cli-and-manifold-audit.md]
```

---

## 5. Git Branching, Commit, and Merge Governance

- **Branch notation:** `<scope>/<#issue-id | None>-<intuitive-short-desc>`
- **Allowed scopes:** `feat`, `fix`, `refactor`, `perf`, `test`, `docs`, `build`, `ci`, `chore`
- **Commit notation:** `<type>: <intuitive-minimal-viable-desc>`
- **Merging rules:**
  - All changes reach `main` through PRs.
  - Default: squash and merge (PR titles in commit format).
  - Fallback: merge commit only for long-lived branches or deliberate step chains.
  - Avoid rebase merging; delete branch after/during merging.
