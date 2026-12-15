# xCAD DWG/DXF Spatial Filter, Multi-Cycle Hatch, MTEXT Paragraph & Parametric Entity Parity Specification

> **Status**: Normative Original-IP Specification (Iteration 1 — `CURRENT_XCF_ENCODER_VERSION = 8`)
> **Scope**: `xcad-dwg-sandbox`, `xcad-vectorizer`, `xcad-storage`, `xcad-server`, `@xcad/web`

This specification defines the vendor-neutral mathematical models, topological predicates, typography layout rules, and geometric expansion contracts for Iteration 1 viewing parity improvements in `xCAD`. All formulas are derived strictly from public CAD geometry, computational geometry (planar graph face traversal), and engineering drawing conventions.

---

## 1. Keyhole Inverted `SPATIAL_FILTER` Unwrapping & Finite `$XCLIPFRAME` Isolation (`R25`)

### 1.1 Mathematical Representation of Keyhole Inverted Boundaries
In CAD block clipping (`SPATIAL_FILTER` / `XCLIP`), an inverted clip region (keep outside a polygonal hole, discard inside) is sometimes encoded without an auxiliary `ACAD_XREC_ROUNDTRIP` override by bridging an enormous synthetic outer bounding frame (`±1e10` clip-space coordinates) to the finite inner hole contour via a zero-width slit (keyhole polygon).

When rendered naively as an ordinary polygon:
- `$XCLIPFRAME ∈ {1, 2}` emits border strokes spanning `±1e10`, exploding layout `extents` and collapsing full-extents framing to a sub-pixel dot;
- Inverted hole semantics are lost unless the outer infinity frame is unwrapped.

### 1.2 Deterministic Unwrapping Predicate (`unwrap_keyhole_spatial_filter`)
Given raw 2D clip-space vertices $P = [p_0, \dots, p_{n-1}]$ and initial boolean `inverted`:

1. **Minimum Vertex Guard**: If $n < 7$, return $(P, \text{inverted})$ unchanged.
2. **Infinity-Box Vertex Predicate**:
   $$\text{is\_inf\_box}(u, v) \iff |u| \ge 10^8 \;\lor\; |v| \ge 10^8$$
3. **Partition**:
   - Count finite infinity-box vertices $n_{\infty} = |\{p \in P : \text{finite}(p) \land \text{is\_inf\_box}(p)\}|$.
   - Collect finite interior vertices $I = [p \in P : \text{finite}(p) \land |p_x| < 10^8 \land |p_y| < 10^8]$ in original order.
4. **Bridge Duplicate Stripping**:
   - Remove consecutive near-duplicate slit vertices where $\|I_k - I_{k-1}\|_2 < 10^{-6}$.
   - If $|I| \ge 4$ and $\|I_0 - I_{|I|-1}\|_2 < 10^{-6}$, strip the duplicate closing slit vertex $I_{|I|-1}$.
5. **Unwrap Rule (Geodetic-Safe Enclosure Guard)**:
   - Require $n_{\infty} \ge 4$, $|I| \ge 3$, and verify that the AABB of infinity-box vertices strictly encloses the AABB of $I$ on all four sides with span $\ge \max(10^8, 100 \cdot \text{span}(I))$ and per-side margin $\ge \max(10^7, 10 \cdot \text{span}(I))$ (preventing misclassification of finite geodetic survey polygons straddling $10^8$).
   - If satisfied, return $(I, \neg \text{inverted})$; otherwise return $(P, \text{inverted})$ unchanged.

### 1.3 Vectorizer `$XCLIPFRAME` & Extents Invariants
- Both DWG `resolve_insert_spatial_filter` and DXF `SPATIAL_FILTER` post-resolution apply `unwrap_keyhole_spatial_filter`.
- In `xcad-vectorizer`, `ClipVolume` operates strictly on the unwrapped finite contour and toggled `inverted` flag so interior hole geometry is discarded while exterior block geometry is retained across lines, arcs, solid fills, and text.
- When `$XCLIPFRAME ∈ {1, 2}`, clip-frame border segments are emitted strictly from finite bounded vertices (`|x| < 1e8 && |y| < 1e8` in clip space), guaranteeing finite `HEAD.wcs_extents`.

### 1.4 Proxy Graphics Explicit Sub-Entity Color Preservation
- When a `proxy_graphics` stream emits explicit non-`ACI 7` color opcodes (`0x0E` indexed color such as `ACI 1` red, or `0x16` `TrueColor` / `0xC3` indexed color) inside a custom entity hosted on an `ACI 7` parent layer, resolved sub-primitives MUST set `is_aci7 = false` (`LINE_FLAG_ACI7 == 0`, `TRI_FLAG_ACI7 == 0`) and preserve their explicit RGBA color across dark and light canvas themes.

---

## 2. Non-Polyline `HATCH` Multi-Cycle Extraction & Open-Gap Rejection (`R25`)

### 2.1 Multi-Island & Dangling-Edge Boundary Topology
Derived non-polyline `HATCH` boundary paths (notably `flag & 0x20 != 0`, e.g., `flag = 33 = 0x20 | 0x01`) may contain:
- Multiple disjoint closed island contours packed inside a single boundary path entry;
- Overshooting intersecting edge segments forming one or more interior planar faces;
- Unclosed dangling wall or construction edge chains with large endpoint gaps.

Previously, selecting only the single largest cycle dropped sibling islands, and unconditionally force-closing open chains produced giant cross-drawing triangular fans.

### 2.2 Multi-Cycle Extraction Contract (`chain_hatch_loop_multi_cycles`)
Given non-polyline edge chains $E = [e_0, \dots, e_{m-1}]$ and `loop_flags`:

1. **Open-Gap Tolerance**:
   For any candidate chain with arc-length perimeter $L = \sum_k \|v_{k+1} - v_k\|_2$, define the closure threshold:
   $$\tau_{\text{gap}}(L) = \max(0.05,\; 10^{-3} \cdot L)$$
   A chain with closing gap $g = \|v_{\text{end}} - v_{\text{start}}\|_2 > \tau_{\text{gap}}(L)$ MUST NOT be force-closed.
2. **Connected-Component Multi-Cycle Extraction**:
   - Fast path: if edges are already ordered head-to-tail within $\epsilon_{\text{join}}$ and close within $\tau_{\text{gap}}(L)$ with non-zero signed area $|A| > 10^{-9}$, emit the single closed cycle.
   - Otherwise, partition edges into endpoint-connected chains (extending both tail and head within adaptive join tolerance).
   - Every connected chain that closes within $\tau_{\text{gap}}(L)$ with $|A| > 10^{-9}$ and $\ge 3$ vertices (or $\ge 2$ vertices with non-zero bulge) is emitted as an independent closed cycle.
3. **Planar Cross-Edge Splitting & All Interior Face Collection**:
   - Unclosed leftover straight-segment edges (within segment and split complexity caps) enter planar intersection splitting, spatial vertex snapping, and iterative degree-1 dangling-tail pruning.
   - Walking directed half-edges by tightest clockwise turn from the incoming back-vector traces every bounded interior face in counter-clockwise orientation with strictly positive rebased signed area $A > 10^{-9}$, while unbounded outer component boundaries have $A < -10^{-9}$.
   - All distinct positive-area simple interior faces are emitted as independent `CadHatchLoop` entries (multi-island support).
4. **Dangling Open-Chain Rejection**:
   - Remaining leftover chains whose step gap or closing gap exceeds $\tau_{\text{gap}}(L)$ are discarded (`0` forced-closure triangles).

---

## 3. `MTEXT` Paragraph Indentation (`\px` vs `\p`) & Tab-Stop Disambiguation (`R26`)

### 3.1 Dual Unit Modes
`MTEXT` paragraph formatting escapes (`\p...;`) appear in two distinct coordinate conventions:

1. **Relative Text-Height Multiples (`\px...;`)**:
   - Prefixed with `x` (e.g., `\pxi-2,l3,r0,t5,10;`).
   - Parameters `i` (first-line indent relative to left indent), `l` (left indent), `r` (right indent), and `t` (comma-separated tab stops) are direct multiples of nominal entity text height $H$, clamped to $[-50.0, 50.0]$.
2. **World-Unit Mode (`\p...;` without `x`)**:
   - Without `x` prefix (e.g., `\pi-1000,l1500,t500;`).
   - Parameters are normalized against nominal entity text height $H$:
     $$v_{\text{em}} = \begin{cases} \text{clamp}(v, -50, 50), & |v| \le 8.0 \;\land\; H \ge 50.0 \\ \text{clamp}(v / H, -50, 50), & \text{otherwise} \end{cases}$$

### 3.2 Line Origin, Effective Width & Tab-Stop Advancement
For a paragraph with resolved world indents $(I_{\text{first}}, I_{\text{left}}, I_{\text{right}})$ and sorted positive tab stops $T = [t_1, \dots, t_k]$:
- **First line start X**: $X_0 = I_{\text{left}} + I_{\text{first}}$
- **Wrapped continuation line start X**: $X_{\text{wrap}} = I_{\text{left}}$
- **Effective right margin** (when `rect_width` $W > 0$): $X_{\max} = \max(W - I_{\text{right}},\; I_{\text{left}} + H)$, yielding continuation usable width $W_{\text{eff}} = W - (I_{\text{left}} + I_{\text{right}})$.
- **Inline tab (`\t`) stop selection** at horizontal cursor $x$:
  1. Smallest explicit tab stop $t_j \in T$ with $t_j > x + 10^{-6}$;
  2. Otherwise, if hanging indent leaves $x < I_{\text{left}} - 10^{-6}$, snap to $I_{\text{left}}$;
  3. Otherwise, advance to the next uniform grid stop $(\lfloor x / \Delta t \rfloor + 1) \cdot \Delta t$, where $\Delta t = t_k$ if $T$ is non-empty and $t_k > 10^{-3}$, else $4 H$.

---

## 4. Parametric Architectural Text & 5-Port Pipe Fitting Refinements (`R26`)

### 4.1 `AecMText` Exact `line_gap` & `align_mode ∈ {10, 11, 12}` Baseline Anchoring
- **Paper-Unit Scaling & Exact Line Gap**: When `height` is scaled by `paper_scale`, paper-unit `ref_w` (`ref_w < max(3h, 1200)`) and paper-unit `line_gap` (`line_gap < 0.2h && line_gap <= 10 * height`) are scaled consistently by `paper_scale` so multiline boxes never collapse to 1-character-per-row vertical streaks. When resolved `line_gap > 0.0`, row-to-row baseline step is $\Delta Y = h + \text{line\_gap}$, represented via `CadMTextLineSpacing::exact_from_gap(h, line_gap)` (`style = 2`, factor up to `50.0` so valid large gaps are never truncated). Optional background wipeout masks (`mask_flags & 1 != 0`) align to the resolved insertion anchor and downward multiline growth.
- **Baseline Alignment Modes `10..=12`**:
  - `10` = Baseline Left, `11` = Baseline Center, `12` = Baseline Right.
  - For `AecMText`, map to Top-Left (`1`), Top-Center (`2`), Top-Right (`3`) attachment while shifting the insertion point perpendicular to the text X-axis by $+h$:
    $$\mathbf{P}_{\text{top}} = \mathbf{P}_{\text{base}} + h \cdot (-\sin\theta,\; \cos\theta,\; 0)$$
    so row `0` sits strictly on the baseline $\mathbf{P}_{\text{base}}$ and subsequent rows grow downward.
  - For single-line `AecText`, map `10 -> (0, 0)`, `11 -> (1, 0)`, `12 -> (2, 0)` (Baseline Left / Center / Right).

### 4.2 `PipeFitting` Multi-Port Cross-Flange Ticks & Vertical Riser Circle
- When a `PipeFitting` provides $\ge 2$ 3D port direction vectors (either following `center` in the bitstream or via property map entries) with characteristic radius $r_{\text{scale}} = \text{clamp}(0.75 \cdot s_{\text{paper}}, 45 \cdot s_{\text{blk}}, 150 \cdot s_{\text{blk}})$:
  - Emit branch stubs of length $r_{\text{scale}}$ along each horizontal unit direction $\hat{u}_i$ ($|d_z| \le 0.7$).
  - When total port count $\ge 4$, emit a perpendicular flange tick of half-width $0.35 \cdot r_{\text{scale}}$ across each horizontal branch near $0.85 \cdot r_{\text{scale}}$ to distinguish 4-way crosses from overlapping unconnected pipes.
  - When any port (e.g., 5th vertical riser port) satisfies $|d_z| > 0.7$, overlay a riser circle centered at `center` with radius $r = 0.6 \cdot r_{\text{scale}}$.
- When no port vectors are present, preserve the legacy 3-primitive circle + crosshair representation.

---

## 5. Cache Version & Verification Contract

- `CURRENT_XCF_ENCODER_VERSION` increments from `7` to `8`, triggering automatic request-driven re-encoding of stale `v7` caches.
- Regression coverage is locked across Layer 1 (`ir.rs`, `text_codes.rs`, `aec_qa_parity.rs`, `qa_viewing_parity.rs`), Layer 2 (`dwg_viewing_regression.rs` `R25` & `R26`), Layer 3 (`e2e/dwg-viewing-regression.spec.ts`), and the black-box corpus audit CLI (`crates/xcad-vectorizer/examples/audit_external_corpus.rs`).
