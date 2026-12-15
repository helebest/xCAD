# xCAD DWG/DXF Viewing Parity Regression Suite (`R01`–`R26`)

This document specifies xCAD's permanent, specification-driven automated regression suite covering 26 DWG/DXF container, checksum/recovery, 64-bit bitstream, viewing, layout, typography, hatch-trimming, 2D HUD, adaptive-curve, `f32` quantization, text-indexing, and architectural/MEP custom-entity invariants (`R01`–`R26`).

Every regression case is verified using deterministic synthetic CAD fixtures across up to three automated layers:

1. **Layer 1 — Vectorizer & AEC Integration** (`crates/xcad-vectorizer/tests/qa_viewing_parity.rs` and `crates/xcad-dwg-sandbox/tests/aec_qa_parity.rs`): verifies `CadDocument` custom-entity expansion, `XCF1` primitive streams (`LIN0`, `TRI0`, `TXT0`, `ARC0`, `RNG0`, `HEAD`), and `SRH0`/`CHR0` search-index geometry.
2. **Layer 2 — Full Server Pipeline** (`crates/xcad-server/tests/dwg_viewing_regression.rs`): exercises real HTTP uploads (`POST /api/v1/drawings`), DXF parsing, AEC bitstream expansion, vectorization, `PackStore` persistence, SQLite `encoder_version` upgrade behavior, `GET .../xcf`, and `GET .../search.xcf`.
3. **Layer 3 — Real Browser WebGL2 E2E** (`e2e/dwg-viewing-regression.spec.ts`): uploads synthetic DXF payloads (including binary `ACAD_PROXY_ENTITY` bitstreams resolved at runtime from `crates/xcad-dwg-sandbox/src/aec/class_registry.rs`) into live Chromium WebGL2, verifying canvas pixel regions, `Ctrl+F` `search.xcf` queries, layout switching, and zero runtime console/page errors.

---

## Verification Matrix (`R01`–`R26`)

| Case ID | Domain | Expected Disposition | Layer 1 (`qa_viewing_parity.rs`) | Layer 2 (`dwg_viewing_regression.rs`) | Layer 3 (`e2e/dwg-viewing-regression.spec.ts`) |
| :--- | :--- | :--- | :--- | :--- | :--- |
| `R01` | Model extents outlier guard & cache upgrade | Regression locked | `model_space_extents_rejects_sparse_outliers_while_preserving_small_and_paper_layouts`, `entity_level_robust_extents_rejects_huge_stray_insert_and_preserves_rte_precision` | `r01_outlier_block_excluded_from_model_extents_and_stale_encoder_v1_auto_upgrades` | `R01 + R02 + R08` E2E spec |
| `R02` | Nested `XCLIP` (`SPATIAL_FILTER`) & `$XCLIPFRAME` | Regression locked | `xclip_clips_insert_geometry_isolates_wcs_extents_and_honors_xclipframe`, `xclipframe_1_uses_plottable_insert_layer_while_2_routes_to_non_plottable_layer` | `r02_nested_xclip_zero_gap_leak_in_xcf_and_srh0_and_xclipframe_modes` | `R01 + R02 + R08` E2E spec |
| `R03` | Scaled block OCS `HATCH` & `Sheet` schedule grid/symbols | Regression locked | `wave2_r4_sheet_v6_row_col_mode2_grid_flag27_upscale_and_textstyle_filter` (`aec_qa_parity.rs`) | `r03_scaled_block_ocs_hatch_and_schedule_sheet_grid_symbols` | `R03 + R05 + R06` E2E spec |
| `R04` | TrueType CJK ASCII width, `$MIRRTEXT=0`, `$ATTMODE=1` | Regression locked | `truetype_cjk_style_uses_halfwidth_proportional_ascii_metrics`, `mirrtext_zero_unmirrors_shx_and_ttf_text_while_mirrtext_one_preserves_mirror`, `attmode_controls_insert_attribute_visibility` | `r04_truetype_cjk_ascii_width_mirrtext_upright_and_attmode_hidden_attrib` | `R04 + R09 + R10 + R11 + R12` E2E spec |
| `R05` | Complex `LTYPE` upright text & thin wide-polyline hairline | Regression locked | `complex_linetype_emits_embedded_text_upright_and_keeps_negative_gaps_open`, `thin_wide_and_var_width_ribbons_emit_hairline_centerline_honoring_xclip_and_snap_dedup` | `r05_complex_linetype_upright_text_and_thin_wide_polyline_hairline_backup` | `R03 + R05 + R06` E2E spec |
| `R06` | `Dimension2` angle/offset order, trough `CableTray`/`EFitting`, `0.001x` meter `Equipment` | Regression locked | `wave2_dimension_angle_before_dist_and_paper_scale_offset`, `slice3_cable_tray_default_flags_trough_style_and_connected_end_caps`, `wave2_r2_equipment_and_valve_meter_unit_scaling_and_proxy_fallback` (`aec_qa_parity.rs`) | `r06_dimension2_order_trough_cable_tray_efitting_and_meter_equipment` | `R03 + R05 + R06` E2E spec |
| `R07` | Paper-space `$PEXTMIN`/`$PEXTMAX` & multi-viewport clipping | Regression locked | `paper_layout_falls_back_to_pextmin_pextmax_when_empty`, `xclip_in_side_view_paper_viewport_clips_in_model_wcs_with_nonzero_z` | `r07_paper_space_pext_extents_and_multi_viewport_clipping` | `R07` E2E spec |
| `R08` | `MultiLeader` trailing sentinel guard & shelf anchoring | Regression locked | `r08_multileader_tail_sentinel_anchors_text_to_shelf_with_zero_gap_strays` | `r08_multileader_sentinel_tail_anchors_shelf_and_keeps_gap_band_empty` | `R01 + R02 + R08` E2E spec |
| `R09` | `MultiLeader` multi-line stacking, `\U+XXXX` decoding & solid leader linetype | Regression locked | `r09_multileader_multiline_unicode_escape_and_continuous_leader_on_dashed_layer` | `r09_multileader_multiline_unicode_escape_and_solid_leader_on_dashed_layer` | `R04 + R09 + R10 + R11 + R12` E2E spec |
| `R10` | `Elevation` dual-elevation separator formatting & world-unit height guard | Regression locked | `r10_elevation_dual_separator_and_world_unit_height_guard` | `r10_elevation_dual_separator_formatting_and_world_unit_height_guard` | `R04 + R09 + R10 + R11 + R12` E2E spec |
| `R11` | Vertical `Arrow` upright rotation, world-unit height guard, `%%%` escape & solid shaft | Regression locked | `r11_vertical_arrow_upright_rotation_world_height_percent_escape_and_solid_shaft` | `r11_vertical_arrow_upright_rotation_world_height_percent_escape_and_solid_shaft` | `R04 + R09 + R10 + R11 + R12` E2E spec |
| `R12` | Vertical-wall `Opening` 2D block binding & explicit room-side horizontal label | Regression locked | `r12_vertical_wall_opening_block2d_and_explicit_room_side_horizontal_label` | `r12_vertical_wall_opening_block2d_and_explicit_room_side_horizontal_label` | `R04 + R09 + R10 + R11 + R12` E2E spec |
| `R13` | Wide `LWPOLYLINE` on dashed layer (positive native-CAD baseline) | Native baseline preserved | `r13_wide_lwpolyline_on_dashed_layer_preserves_native_dashed_quads` | `r13_wide_lwpolyline_on_dashed_layer_preserves_native_dashed_quads` | Covered by Layer 1 & Layer 2 deterministic geometry assertions |
| `R14` | R2004+ incremental container, `AcDb:Handles` microblocks & completeness breaker | Regression locked | `unpack_r2004_handles_incremental_gaps_stale_hdr_offset_and_large_preview`, `decode_handles_handles_microblock_zero_padding_overwrite_and_strict_framing`, `r14_synthetic_incremental_r2004_dwg_recovers_all_entities_and_trips_circuit_breaker` | `r14_incremental_r2004_dwg_uploads_cleanly_and_missing_model_returns_400` | `R14` E2E spec |
| `R15` | DWG/DXF `DIMENSION COMMON` OCS affine transform (`*Dnnn`) & `encoder_version = 3` | Regression locked | `r15_decode_dimension_parses_r2000_r2010_and_r2018_common_transform`, `r15_dxf_dimension_preserves_clone_ins_pt_ocs_rotation_and_extrusion`, `r15_nested_block_dimension_transform_closes_coordinates` | `r15_nested_block_dimension_positions_lines_and_search_inside_plan` | `R15 + R16` E2E spec |
| `R16` | Multi-anonymous `*Paper_Space`, strict `$PEXT`, multi-sheet extents & uninitialized default Paper viewport | Regression locked | `r16_dwg_disambiguates_duplicate_paper_space_blocks_strict_pext_and_layout_meta`, `r16_dxf_parses_tilemode_strict_pext_and_layout_plot_limits_extents`, `r16_multi_sheet_insert_strip_extents_and_uninitialized_paper_viewport_synthesis` | `r16_uninitialized_paper_layout_normalizes_imperial_sheet_and_synthesizes_viewport` | `R15 + R16` E2E spec |
| `R17` | Three-tier SHX/BigFont metrics (`0x20`, GB/T 14691, ISOCP, `txt.shx`) & glyph-stroke hairline | Regression locked | `r17_three_tier_shx_and_bigfont_metrics_avoid_double_compression`, `r17_r18_vectorizer_glyph_hairline_gb_narrow_and_mtext_table_clearance` | `r17_bigfont_space_gb_narrow_metrics_and_glyph_stroke_hairline` | `R17` E2E spec |
| `R18` | TrueType Cap-Height (`upm/capHeight`), `MTEXT` line spacing, `\P\P` table clearance, `TXT0` family/style & `U+25CB` circle guard | Regression locked | `r18_dxf_style_acad_xdata_isolates_annotative_and_parses_1071_and_mtext_spacing`, `r18_truetype_cap_height_inline_bold_italic_and_mtext_spacing_modes`, `r17_r18_vectorizer_glyph_hairline_gb_narrow_and_mtext_table_clearance` (+ `@xcad/sdk` `cjk-typography-atlas.test.ts`) | `r18_truetype_cap_height_mtext_spacing_table_clearance_and_v3_to_v4_upgrade` | `R18` E2E spec |
| `R19` | Derived `HATCH` planar cross-edge trimming & 2D `$UCSICON` HUD (`LAYOUT_FLAG_UCSICON_OFF`) | Regression locked | `r19_derived_asymmetric_hatch_trim_and_ucsicon_layout_flag` (+ `xcf.rs`, `ir.rs`, `dxf/mod.rs`, `ucs-icon.test.ts`, `ucs-icon-overlay.test.ts`) | `r19_derived_hatch_trimming_and_ucsicon_off_lay0_roundtrip` | `R19` E2E spec |
| `R20` | World-scale adaptive `SPLINE`/`CIRCLE`/`ARC`/`ELLIPSE` (`$INSUNITS` mm), block spline cache, `2000`-period dash guard & OSnap self-chord filter | Regression locked | `r20_adaptive_arc_circle_ellipse_world_mm_steps_and_quadrant_alignment`, `r20_adaptive_spline_flat_micro_unclamped_hairpin_meter_and_closed_micro`, `r20_block_spline_cache_twelve_inserts_match_single_evaluation_exactly` (+ `curves.rs`, `linetype.rs`, `snap.rs` unit tests) | `r20_r21_adaptive_spline_block_compression_f32_sliver_elision_and_v4_to_v5_upgrade` | `R20 + R21` E2E spec |
| `R21` | Stage 8 post-`f32` RTE sliver elision, explicit-dot preservation & isolated `1-ULP` micro-entity nudge (`encoder_version = 5`) | Regression locked | `r21_post_f32_sliver_elision_keeps_dots_and_nudges_isolated_micro_entities_by_one_ulp` | `r20_r21_adaptive_spline_block_compression_f32_sliver_elision_and_v4_to_v5_upgrade` | `R20 + R21` E2E spec |
| `R22` | R2004+ `IEEE CRC-32` / `secondHeaderAddr` mirror recovery, `oda_adler32` & per-object `oda_crc16` Fail-Closed checksums, `> 32 MiB` bounded dictionary streaming & `u64` `> 256 MiB` bitstream | Regression locked | `r22_open_object_frame_allows_over_32mib_and_verifies_oda_crc16`, `r22_decode_dictionary_streams_large_bloat_dict_retaining_only_needed_keys`, `r22_oda_adler32_and_ieee_crc32_match_known_vectors`, `r22_r2004_checksums_fail_closed_and_second_header_mirror_recovers`, `r22_reassemble_section_rejects_overlapping_pages_on_core_sections`, `r22_bit_reader_u64_cursor_and_r2007_string_stream_exceed_256mib_and_512mib_bits`, `r22_over_256mib_relocated_core_tables_mirror_recovery_and_fail_closed_checksums` | `r22_over_256mib_relocated_dwg_mirror_recovery_and_fail_closed_checksums` | `R22` E2E spec |
| `R23` | `MTEXT` inline `\F<primary>,<bigfont>` SHX pair resolution, Tier-2 BigFont compact fullwidth punctuation (`80/127 H`) & `v5 -> v6` auto-upgrade | Regression locked | `decodes_uppercase_shx_font_and_lowercase_truetype_font_with_scope_restore`, `inline_shx_pair_and_single_shx_overrides_resolve_without_truetype_cap_inflation`, `r23_mtext_inline_shx_pair_override_and_bigfont_punct_clears_following_section` | `r23_mtext_inline_shx_pair_clears_section_and_v5_to_v6_auto_upgrades` | `R23` E2E spec |
| `R24` | `Sheet` schedule-table style-aware per-line cell text width fitting, `style_meta` propagation, `EmHeight` registration & `v6 -> v7` auto-upgrade | Regression locked | `r24_sheet_cell_text_style_aware_width_fitting_and_em_height_handles` (`aec_qa_parity.rs`), `r24_sheet_cell_text_fits_column_borders_and_em_height_in_xcf_and_srh0` | `r24_sheet_cell_text_fits_column_borders_and_v6_to_v7_auto_upgrades` | `R24` E2E spec |
| `R25` | Keyhole inverted `SPATIAL_FILTER` unwrapping, finite `$XCLIPFRAME`, `HATCH flag = 33` multi-island extraction & open-gap rejection, proxy explicit non-`ACI 7` color lock & `v7 -> v8` auto-upgrade | Regression locked | `r25_unwrap_keyhole_spatial_filter_extracts_finite_hole_and_toggles_inverted` (`ir.rs`), `r25_chain_hatch_loop_multi_cycles_extracts_islands_and_rejects_open_gaps` (`ir.rs`), `r25_keyhole_inverted_xclip_hatch_multi_island_and_proxy_explicit_color_lock` | `r25_keyhole_xclip_hatch_flag33_multi_island_and_v7_to_v8_auto_upgrade` | `R25` E2E spec |
| `R26` | `MTEXT` `\px` vs `\p` paragraph indent/tab disambiguation, `AecText`/`AecMText` `align_mode 10..12` baseline & `line_gap`, 5-port `PipeFitting`, & `AppTopbar` layout wheel horizontal scroll | Regression locked | `r26_mtext_px_and_world_p_paragraph_indent_and_tabs` (`text_codes.rs`), `r26_aec_mtext_baseline_align_10_to_12_and_exact_line_gap` & `r26_pipe_fitting_four_port_flange_ticks_and_five_port_riser_circle` (`aec_qa_parity.rs`), `r26_mtext_px_world_p_indent_tabs_aec_mtext_baseline_line_gap_and_pipe_fitting_5port` | `r26_mtext_px_world_p_aec_mtext_pipe_fitting_and_18_layouts` | `R26` E2E spec |

---

## Detailed Case Specifications

### `R01` — Model-Space Outlier Extents & Automatic `encoder_version` Cache Upgrade
- **Input Conditions**:
  - A `Model` layout containing a dense primary plan (`>= 64` primitives spanning a bounded engineering coordinate region) plus an astronomical stray `INSERT` placed at `~2.62e9` WCS coordinates.
  - A persisted SQLite `xcad_layouts` record seeded with stale `encoder_version = 1` pointing to an empty legacy `XCF` slice.
- **Mathematical & Rendering Invariants**:
  - Robust entity-level extents discard the `2.62e9` outlier so `HEAD.wcs_extents` tightly encloses only the primary drawing cluster (`width < 1.2e6`, `height < 1.0e6`), keeping floating-point RTE precision intact and distributing rendered geometry across all primary canvas quadrants on initial Zoom Extents.
  - Requesting `/api/v1/drawings/{docId}/layouts/{layoutId}/xcf` automatically detects `encoder_version < CURRENT_XCF_ENCODER_VERSION`, re-encodes from stored source bytes in a single batched pass, updates `encoderVersion == CURRENT_XCF_ENCODER_VERSION`, and returns fresh geometry.

### `R02` — Nested `XCLIP` (`SPATIAL_FILTER`) Isolation & `$XCLIPFRAME` Modes
- **Input Conditions**:
  - Nested `INSERT` hierarchies carrying `ACAD_FILTER -> SPATIAL -> SPATIAL_FILTER` clip boundaries leaving an explicit clipped-out gap band between clipped regions, tested under `$XCLIPFRAME = 0`, `1`, and `2`.
- **Mathematical & Rendering Invariants**:
  - Strictly `0` `LIN0` segments, `0` `TRI0` triangles, `0` `TXT0` records, and `0` `SRH0` search runs leak into the clipped-out gap band.
  - `$XCLIPFRAME = 0` emits no boundary frame; `$XCLIPFRAME = 1` emits plottable clip-frame edges; `$XCLIPFRAME = 2` emits non-plottable display-only clip-frame edges.
  - In WebGL2 E2E, the clipped-out gap band on screen contains `0` non-background pixels.

### `R03` — Scaled Block OCS `HATCH` Non-Degradation & `Sheet` Schedule Table Grid/Symbols
- **Input Conditions**:
  - A patterned `HATCH` (`ANSI31`/`ANSI34`) inside a scaled `INSERT` block, plus a custom `Sheet` schedule table (`sheet_ver >= 4`) where table-level inner grid styles are `mode = 1` (visible), per-row/per-column styles use `mode = 2` (inherit table style), and cells contain `^B{BLOCK=...}` embedded legend blocks with template attributes.
- **Mathematical & Rendering Invariants**:
  - Patterned hatch lines are evaluated in local block OCS without collapsing into translucent solid washout quads.
  - `Sheet` expansion emits complete inner horizontal and vertical grid lines via `mode = 2` inheritance and scales/centers embedded legend blocks while preserving explicit template text (and excluding raw internal style tokens).

### `R04` — TrueType CJK Half-Width ASCII Metrics, `$MIRRTEXT = 0`, and `$ATTMODE = 1`
- **Input Conditions**:
  - ASCII dimension strings (`"2400*5300"`) using a TrueType CJK style (`width_factor = 0.7`, `height = 500`), mirrored `INSERT` blocks containing SHX and TrueType text with `$MIRRTEXT = 0`, and an `INSERT` carrying both visible (`flags = 0`) and hidden (`flags = 1`) `ATTRIB` entities under `$ATTMODE = 1`.
- **Mathematical & Rendering Invariants**:
  - Proportional half-width ASCII advance under TrueType Cap-Height (`SimHei 256/178`) keeps standard `TEXT` `"2400*5300"` bounded strictly inside a `2400 mm` bay (`~2265 mm`, vs SHX `~2992 mm` spillover), while custom AEC single-line `em_height` text stays in `1400..1850 mm` (`2.8..3.7 * H`).
  - Under `$MIRRTEXT = 0`, every rendered text quad preserves positive upright determinant (`det(basis_u, basis_v) > 0`, `basis_u.x > 0`, `basis_v.y > 0`).
  - Under `$ATTMODE = 1`, hidden attributes (`flags & 1 != 0`) are excluded from both `TXT0` rendering and `SRH0` search results, while visible attributes remain rendered and searchable.

### `R05` — Complex `LTYPE` Upright Embedded Text & Thin Wide-Polyline Hairline Backup
- **Input Conditions**:
  - A right-to-left line using a complex `LTYPE` carrying upright (`74 = 0x02 | 0x08`) embedded text (`"BC"` / `"SD"` / `"GAS"`) with negative gap spans, plus a narrow wide `LWPOLYLINE` (`const_width = 100` inside a `100,000`-unit layout span).
- **Mathematical & Rendering Invariants**:
  - Embedded complex-linetype text stays upright (`basis_u.x > 0`, `basis_v.y > 0`) inside open negative gaps.
  - Thin wide polylines emit a `1 px` `LIN0` centerline backup (`lwt_01mm == 0`, flagged with `LINE_FLAG_LINETYPE_DASH` to prevent snap/measure double-counting) alongside `TRI0` ribbons so they remain visible (`nonBgCount > 0`) at full-extents WebGL2 zoom without sub-pixel disappearance.

### `R06` — `Dimension2` Wire Order, Trough `CableTray` & `EFitting`, and Meter-Unit `Equipment`
- **Input Conditions**:
  - A horizontal `Dimension2` (`dim_angle` preceding `dim_line_dist` in paper scale), a trough-style `CableTray` (`Style = 0` with `SegShow = 1`) paired with a multi-port `EFitting`, and a meter-unit `Equipment` (`unit_scale = 0.5 < 5.0`) linked to a symbol block inside a `1000x` meter-to-millimeter parent block.
- **Mathematical & Rendering Invariants**:
  - `Dimension2` produces orthogonal dimension lines anchored cleanly at the expected offset with zero radial fly-lines toward the origin.
  - Trough `CableTray` (`Style = 0`) emits side rails without ladder rungs, and `EFitting` generates clean multi-port branch geometry.
  - Meter-unit `Equipment` emits its linked block `INSERT` at `0.001x` scale so millimeter parent transforms yield true `1:1` equipment dimensions.

### `R07` — Paper-Space `$PEXTMIN`/`$PEXTMAX` Extents & Multi-Viewport Clipping
- **Input Conditions**:
  - A multi-layout drawing with paper-space `$PEXTMIN`/`$PEXTMAX` header bounds and multiple paper-space `VIEWPORT` entities (rectangular and non-rectangular polygonal `VPC0` clip boundaries) viewing model geometry.
- **Mathematical & Rendering Invariants**:
  - Paper-space layouts honor `$PEXTMIN`/`$PEXTMAX` fallback bounds when empty and strictly clip projected model geometry to each viewport's rectangular or polygonal boundary with zero spill outside the clip region.
  - Switching layouts in the browser workbench commits cleanly with zero console or page errors.

### `R08` — `MultiLeader` Trailing Sentinel Guard (`-1000.0`) & Shelf Anchoring
- **Input Conditions**:
  - A `MultiLeader` (`ml_ver = 3`, `unit_scale = 100.0`) carrying the `arrow_type` byte before `top_str` and trailing default sentinel bytes `(3.0, -1000.0, 3u8)` after `target_pts`.
- **Mathematical & Rendering Invariants**:
  - Trailing `-1000.0` sentinel bytes are never interpreted as `text_gap_paper`; `top_str` and `bottom_str` remain anchored tightly on `shelf_pt` (`|text_y - shelf_y| < 3 * text_h`).
  - Strictly `0` stray `SRH0`/`TXT0` runs appear in the distant empty band `[shelf_y + 50 * s .. shelf_y + 1500 * s]` (and `0` non-background pixels appear in the empty inter-plan band in WebGL2 E2E).
  - `width_factor` is not artificially compressed to the `0.40` floor when the shelf accommodates the text.

### `R09` — `MultiLeader` Multi-Line Stacking, `\U+XXXX` Unicode Decoding & Solid Leader Linetype
- **Input Conditions**:
  - A `MultiLeader` placed on a dashed layer (`DASH`, `[125, -50]`) whose `bottom_str` contains `\r\n` line breaks and a Unicode escape `\U+00B3` (`³`).
- **Mathematical & Rendering Invariants**:
  - Multi-line strings split into distinct vertically stacked `TXT0` / `SRH0` lines with monotonically decreasing Y baselines and no single-line overlap.
  - `\U+00B3` decodes end-to-end into `³` in both rendered glyphs and `SRH0` searchable text.
  - Leader segments, horizontal shelf, and tick/dot symbols force `linetype = "Continuous"`, rendering as solid `LIN0` strokes even when hosted on a dashed layer.

### `R10` — `Elevation` Dual-Elevation `&` / `&=` Separator & World-Unit Height Guard
- **Input Conditions**:
  - `Elevation` symbols with dual-elevation override strings (`"-5.800&218.500"` and `"-5.700&=218.600"`), including a case where `symb.text_height` is already stored in world units (`350.0` with `unit_scale = 100.0`).
- **Mathematical & Rendering Invariants**:
  - Both `"&="` and `"&"` are formatted as single spaces (`"-5.800 218.500"` and `"-5.700 218.600"`), leaving strictly `0` literal `'&'` dual-elevation separators in `SRH0`.
  - World-unit `text_height` values are guarded from being multiplied a second time by `unit_scale` (preserving `~350` world height instead of `35,000`).
  - Elevation triangle and shelf strokes remain solid (`"Continuous"`).

### `R11` — Vertical `Arrow` Upright Rotation, World-Unit Height Guard, `%%%` Escape & Solid Shaft
- **Input Conditions**:
  - A vertical (`+90°`) `Arrow` (`ar_ver = 4`, `unit_scale = 100.0`) hosted on a `DASH` layer with world-unit `symb.text_height = 700.0`, top label `"0.5%%%"`, and bottom label `"下"` at coincident coordinates.
- **Mathematical & Rendering Invariants**:
  - Both labels align upright along the arrow shaft direction (`+90°`, vertical `basis_u` / `adv_u`) rather than horizontal `0°`.
  - World-unit `text_height = 700.0` is preserved (`~700`, never `70,000`).
  - Triple-percent `"0.5%%%"` normalizes cleanly to `"0.5%"`.
  - Coincident top and bottom label positions are offset apart so `"0.5%"` and `"下"` never overlap.
  - The arrow shaft polyline forces `linetype = "Continuous"`, remaining a solid line on a dashed layer.

### `R12` — Vertical-Wall `Opening` 2D Door Block & Explicit Room-Side Horizontal Label
- **Input Conditions**:
  - A vertical `Wall` hosting an `Opening` (`open_ver = 4`, `open_type = 0`) bound via `block2d_id` to a double-leaf 2D door block, with an explicit room-side anchor `dp` offset `(+393.5, +8.0)` into the right room and extended horizontal label rotation `0.0`.
- **Mathematical & Rendering Invariants**:
  - The 2D door block is instantiated on the vertical host wall with swing orientation aligned toward the explicit `dp` room side.
  - The opening tag (`"FM-1522"`) is placed horizontally (`0°`) at the explicit `dp` room-side coordinates, completely clear of the vertical wall bounding box and jambs with zero overlap.

### `R13` — Wide `LWPOLYLINE` on Dashed Layer (Positive Native-CAD Baseline)
- **Input Conditions**:
  - A wide `LWPOLYLINE` (`const_width = 16.0`, length `2000.0`) on a `DASH` layer (`pattern_length = 175.0`, `[125.0, -50.0]`).
- **Mathematical & Rendering Invariants**:
  - Preserves native CAD dashed-ribbon semantics: emits multiple discrete dashed `TRI0` quads separated by hollow negative gaps (total triangulated area matches the `125 / 175` dash duty cycle rather than degrading into a single solid continuous rectangle).

### `R14` — R2004+ Incremental-Save Container, `AcDb:Handles` Split Microblocks & Completeness Circuit Breaker
- **Input Conditions**:
  - Synthetic `AC1024` paginated containers carrying negative free-space gaps in `Section Page Map`, `lastSectionId < sectionMapId`, `pageNumber > sectionArraySize`, stale 32-bit data-page header `startOffset` vs authoritative 64-bit `Section Info` `startOffset`, `31,744 B` `AcDb:Preview` (`> 0x7400`), `AcDb:Handles` split microblocks with `0x00` tail padding, cross-block handle offset overwrites, 64-bit `MC` offsets, and ODA CRC-16 (`seed = 0xC0C1`, poly `0xA001`).
  - Corrupt containers with bad CRC-16, missing `bsz == 2` terminator, non-zero tail bytes, truncated `(UMC, MC)` pairs, missing `*Model_Space`, or `>= 50` handles with `< 5%` recognized objects.
- **Mathematical & Rendering Invariants**:
  - Valid incremental containers unpack losslessly (`DEFAULT_MAX_DECOMP_BYTES = 512 MiB`) and recover the exact latest overwritten entity offsets.
  - Corrupt or incomplete containers fail closed (`SandboxError::MalformedInput` / HTTP `400 Bad Request`) without persisting partial layouts.

### `R15` — DWG/DXF `DIMENSION COMMON` Anonymous Block (`*Dnnn`) OCS Affine Transform
- **Input Conditions**:
  - Binary DWG (`R2000`, `R2010`, `R2018`) and DXF `DIMENSION` entities inside nested blocks carrying non-zero `clone_ins_pt` (`12/22/32`), `ins_rotation` (`54` degrees -> radians), `extrusion` (`210/220/230`), and (in DWG) `ins_scale` with `0.0 -> 1.0` component guard, alongside non-zero `horiz_dir` (`51`) and `actual_measurement` (`42`).
- **Mathematical & Rendering Invariants**:
  - `*Dnnn` block geometry is transformed via `M_parent * M_ocs * T(clone_ins_pt) * R_z(ins_rotation) * S(ins_scale) * T(-base_pt)` with zero confusion from `horiz_dir` (`51`) or DXF `actual_measurement` (`42`), closing dimension lines and `SRH0` text inside the host plan frame (`CURRENT_XCF_ENCODER_VERSION = 3`).

### `R16` — Multi-Anonymous `*Paper_Space` Disambiguation, Multi-Sheet Robust Extents & Uninitialized Paper Space Default Viewport
- **Input Conditions**:
  - DWG files with duplicate anonymous `*Paper_Space` block headers, zero-span `$PEXTMIN/$PEXTMAX = [0, 0, 0]`, `$TILEMODE` (`0` vs `1`), `LAYOUT` plot/limits/extents metadata (including Imperial `12×9 in` `PLIMMAX`), and multi-sheet horizontal `INSERT` strips spanning `~2.01 km` alongside `19.58 km` isolated outliers.
- **Mathematical & Rendering Invariants**:
  - Duplicate anonymous `*Paper_Space` blocks disambiguate to `*Paper_Space#<handle:x>` without overwriting `doc.blocks`.
  - Zero-span `$PEXTMIN/$PEXTMAX` normalizes to `None`; multi-sheet horizontal `INSERT` strips retain all sheets while rejecting distant outliers (`R01` & `R07` zero regression).
  - Uninitialized `0`-viewport Paper Space layouts normalize Imperial `12×9 in` limits to `304.8×228.6 mm` and synthesize 1 centered default Model viewport (`0.88×` inset or valid `±25%` `ext_min..ext_max`, `1.02×` robust Model fit), while preserving intentionally blank `TILEMODE == 0` `*PAPER_SPACE` sheets.

### `R17` — Three-Tier SHX/BigFont Metrics (`0x20`, GB/T 14691, ISOCP, `txt.shx`) & Glyph-Stroke Hairline
- **Input Conditions**:
  - `TEXT` entities referencing Chinese BigFont styles (`simplex.shx` + `hztxt.shx`), GB/T 14691 narrow styles (`gbenor.shx` + `gbcbig.shx`), `isocp.shx`, and compact `txt.shx`, hosted on heavy lineweight layers (`0.50 mm`), including tightly spaced adjacent labels (`"27/19"` + `"℃"`, `"计算电流"` + `"300A"`) and Tier-1 registered binary `.shx` faces.
- **Mathematical & Rendering Invariants**:
  - Unmounted Chinese BigFont ASCII space (`0x20`) measures `64 / 127 H`, GB narrow BigFont measures `99 / 136 H` (`FangSong` family hint; `hztxt`/`tssdchn`/`khz*` emit `SimHei` hint), `gbenor`/`gbeitc` digits average `0.5628 H`, `isocp*`/`isoct*` average `0.67536 H`, and `txt.shx` averages `0.65 H`.
  - Tier-1 registered native `.shx` faces bypass Tier-2 narrow scaling (zero double compression).
  - Every `LIN0` record carrying `LINE_FLAG_GLYPH_STROKE` forces `lwt_01mm = 0` (hairline) regardless of layer lineweight while non-glyph geometry preserves layer lineweight.

### `R18` — TrueType Cap-Height (`upm / capHeight`), `MTEXT` Line Spacing, `\P\P` Table Clearance & `TXT0` Family/Style Metadata
- **Input Conditions**:
  - `STYLE` tables carrying `"ACAD"` XData (`1000` TrueType family + `1071` bold `0x0200_0000` / italic `0x0100_0000`) alongside `AcadAnnotative` XData, `TEXT` with `'○'` (`U+25CB`) / `'℃'` (`U+2103`), custom AEC single-line text isolated to `1.0 em`, and `MTEXT` with `73=1` (`AtLeast`) / `73=2` (`Exact`), `44` line-spacing factor, `\P\P` blank paragraph rows, and inline `\f<Family>|b1|i1;` overrides, plus a stale `encoder_version = 3` SQLite cache row.
- **Mathematical & Rendering Invariants**:
  - Standard TrueType `TEXT`/`MTEXT`/`ATTRIB` scale by `upm / capHeight` (`SimHei` `256/178`, `SimSun` `256/179`, `Microsoft YaHei` `2048/1506`), closing `7`-char `SimHei` date `"二○二六年一月"` (`H=282.5208, wf=1.2`) to `3413 ± 25 mm`, while custom AEC single-line text remains at `1.0 em`.
  - `'○'` and `'℃'` route fullwidth to `TXT0`; `TXT0` populates `font_off`/`font_len` (canonical family name) and `decor_flags` (`TEXT_DECOR_BOLD = 0x08`, `TEXT_DECOR_ITALIC = 0x10`); halfwidth Katakana/forms (`U+FF61..=U+FFDC`, `U+FFE8..=U+FFEE`) retain `0.5 em` metrics.
  - `MTEXT` `Exact` steps by `(5 / 3) * H * f`, `AtLeast` TrueType CJK steps by `(325 / 179) * H * f` (inheriting active TrueType CJK pitch on blank `\P\P` rows and sizing each gap from the row being placed), clearing embedded table Y-bands with `0` `TXT0`/`SRH0` full-box hits, and stale `encoder_version = 3` layouts automatically re-vectorize to `CURRENT_XCF_ENCODER_VERSION = 4`.

### `R19` — Derived `HATCH` (`flag = 33`) Cross-Edge Trimming & `$UCSICON` `LAY0` / 2D HUD
- **Input Conditions**:
  - Derived (`flag = 33`) `HATCH` boundary loops whose unordered/reversed candidate edges overshoot true corners both symmetrically (`0.5`) and asymmetrically (`+1.0` vs `+6.0`), plus multi-layout drawings specifying `$UCSICON` (`70`), `*Active` `VPORT` (`74` / DWG `VPORT` bits), and Paper `VIEWPORT(id=1)` (`74` / `90` bit `0x20`).
- **Mathematical & Rendering Invariants**:
  - `chain_hatch_loop_edges` Stage 4 splits cross-edge intersections (`3 <= segs <= 256`, `total_splits <= 1024`), merges vertices within `snap_tol = max(1e-5, diag * 1e-5)`, prunes degree-1 dangling tails, and extracts the maximum-area simple Jordan face (`|A| > 1e-9`) with exact area and zero bowtie hollowing (leaving clean Stage 1–3 loops untouched).
  - `XcfLayoutEntry.flags` encodes `LAYOUT_FLAG_UCSICON_OFF` (`1 << 0`) when `$UCSICON` is off for that layout and `0` when on (preserving all existing `XXH3-64` golden hashes and `XcfSceneHead.reserved == [0; 6]`).

### `R20` — World-Scale Adaptive Curves, Block Spline Cache, `2000`-Period Dash Guard & OSnap Self-Chord Filter
- **Input Conditions**:
  - Micro (`R = 0.05 mm`) / semicircular (`R = 60`) / large (`R = 100`, `R = 5000`) circles, arcs and ellipses, a `$INSUNITS = 6` (meters) `0.1 m` circle, collinear / `0.04 mm` micro / unclamped / hairpin-fold / closed-micro / rational high-curvature `SPLINE`s, a curved spline block referenced by `12` `INSERT`s, dashed paths longer than `2000` effective pattern periods, and same-entity untagged arc chords next to a real diameter `LINE`.
- **Mathematical & Rendering Invariants**:
  - `$INSUNITS` (`0..=24`) resolves to physical mm (`0` / `4` / unknown -> `1.0`; Paper layouts and viewport output already in paper mm).
  - Circle / arc / ellipse steps follow the `0.05 mm` sagitta `n = ceil(|sweep| / (2 acos(1 - min(0.5, 0.05 / R_mm))))` with closed counts `>= 8` aligned to multiples of `4` (exact quadrant vertices) and open counts aligned even; the locked smoothness floor (`16` closed / `4` open), the legacy relative sagitta floor (`>= 5e-4 * R` Model / `4e-3 * R` Paper viewport, so large radii never exceed the previous encoder's step count) and safety caps (`256` Model / `64` Paper viewport) are preserved, `ARC0` analytic records are 100% retained, and partially `XCLIP`-clipped curves lift to `min(72, ceil(sweep / 5 deg))` steps.
  - `SPLINE` profiles bound the curve by the **finite** chord `[C(u_min), C(u_max)]` (exact unclamped endpoints, immune to hairpin folds and closed loops); dust (`L_w < 1e-4 mm`) is skipped, degree-1 splines emit their control polyline, flat / micro splines (`d_w <= 1e-3 mm` or `L_w <= 0.05 mm`) emit one exact chord (closed micro loops `P0 -> P_farthest`), and curved splines distribute `0.02 mm` sagitta / `0.25 mm` steps (`[4..=128]`, closed `>= 6`) across all non-degenerate knot spans (`>= 1` interior sample per span) with exact left-limit end closure plus collinear RDP / `O(M)` coalescing.
  - Block-child splines reuse a per-pass profile + `<= 2` sample-slot cache (global `500,000`-point cap) that is bit-identical to recomputation, keeping `THREAD_SWEEP` (`1..=16`) and golden `XXH3-64` hashes byte-exact.
  - Any dashed path (including whole-polyline `PLINEGEN = 0` `LWPOLYLINE`) whose length exceeds `2000` effective periods renders continuous; OSnap `Line x Arc` skips same-entity self chords (both endpoints on the circle within `max(2e-3, r * 1e-4)`) while real diameter / secant intersections survive.

### `R21` — Stage 8 Post-`f32` RTE Sliver Elision & Isolated `1-ULP` Micro-Entity Nudge
- **Input Conditions**:
  - Geometry at `|x|, |y| ~ 700,000 mm` (one `f32` ULP = `0.0625 mm`): polylines with sub-ULP micro edges, collinear micro tails touching surviving vertices, explicit `POINT` dots, and isolated `0.01 mm` `LINE`s / sub-ULP circles.
- **Mathematical & Rendering Invariants**:
  - Explicit dots (`LINE_FLAG_DOT_POINT`: `POINT`, zero-length linetype dots, `HATCH` `DOTS`) stay 100% untouched; every other `LIN0` record satisfies `p0 != p1` after `f32` RTE quantization.
  - Collapsed non-dot slivers are dropped when their entity keeps another drawable record (non-collapsed `LIN0` or visible non-zero-area quantized `TRI0`; OSnap-only `ARC0` never counts) or a surviving same-layer, same-`viewport_id` line touches the collapsed vertex (indexed in `O(orphans)` memory); truly isolated entities keep exactly one longest (`f64`) representative nudged by exactly one `f32` ULP along its dominant axis (`+-0.0 -> +-f32::MIN_POSITIVE`).
  - `LAY0.prim_count`, `ENT0`, `Compact` / `ProgressiveLod0` / tiles derive from the surviving records; `CURRENT_XCF_ENCODER_VERSION = 5` auto-upgrades stale `v4` cache rows, hashes curves from tessellation-independent analytic parameters, and preserves `Intact` drift status for unchanged curve annotations across `v4 -> v5` upgrades while still flagging in-place text edits as `Reshaped`.

### `R22` — R2004+ Fail-Closed Checksums, `secondHeaderAddr` Mirror Recovery, `> 32 MiB` Dictionary Streaming & `> 256 MiB` 64-Bit Bitstream
- **Input Conditions**:
  - Authenticated `AC1024` containers carrying `IEEE 802.3 CRC-32` (`0xEDB88320`), trailing `secondHeaderAddr` mirror headers, `oda_adler32` (`mod 0xFFF1`, `0x15B0` block stride) on `Section Page Map` (`0x41630E3B`), `Section Info` (`0x4163003B`), and 32-byte data pages (`0x4163043B`), plus per-object 2-byte little-endian `oda_crc16` (`seed = 0xC0C1`) trailers.
  - A compact (`~1.6 MiB` on disk via LZ77 zero-run filler pages) `295.18 MB` (`> 256 MiB` = `> 2^31` bits) incremental `AcDb:AcDbObjects` container relocating `0x1` (`BLOCK_CONTROL`), `0x1F` (`*Model_Space`), and `0x22` (`LAYOUT`) past `off = 295,148,548` with `|delta_offset| > 268 MB` 5-byte signed `MC` deltas, `0x00` microblock tail padding, negative Page Map gaps, and `31,744 B` `AcDb:Preview`.
  - Adversarial mutations: wiped primary `0x80..0xEC` header (mirror intact), 1-bit literal data-page payload flip (`LZ77 written == expected_len`), 1-bit system-page checksum flip, mixed zero/non-zero data-page checksums, 1-bit per-object `oda_crc16` flip, overlapping core-section page intervals, and `> 32 MiB` / `5,000+`-entry bloat `AcDbDictionary` records.
- **Mathematical & Rendering Invariants**:
  - `DwgBitReader` and `locate_r2007_string_stream_u64` use pure `u64` bit addressing (`advance_bit_cursor_u64` rejects underflow before unsigned subtraction), and `open_object_frame_with_crc` slices frame headers locally (`<= 16 B`) with `MAX_OBJECT_SIZE_BYTES = 128 MiB`; large dictionaries (`> 4,096` entries) stream-filter to retain only xCAD's 5 required keys with periodic deadline checks.
  - The `295.18 MB` relocated incremental DWG and its primary-header-wiped `secondHeaderAddr` mirror copy both decode losslessly and emit byte-identical `XCF1` vs the compact baseline (rendering cleanly in WebGL2 with `0` console errors).
  - Every 1-bit data-page literal flip, system-page corruption, mixed zero/non-zero checksum, per-object `oda_crc16` flip, or core-section page overlap fails closed (`SandboxError::MalformedInput` / HTTP `400 Bad Request`) with zero dirty DB/pack records.

### `R23` — `MTEXT` Inline `\F<primary>,<bigfont>` SHX Pair Resolution & Tier-2 BigFont Compact Fullwidth Punctuation (`encoder_version = 6`)
- **Input Conditions**:
  - An SHX + BigFont `STYLE` (`PB-AC`: `gbeitc.shx` + `hztxt.shx`, `width_factor = 0.8`) hosting a 9-paragraph `MTEXT` (`H = 169.229`, `rect_width = 5921.613`, `attachment = 1`) carrying AutoCAD inline SHX pair escapes `\A1;{\Fgbenor,hztxt|c134;\C7;...}`, including a 45-character critical single line (1 ASCII + 39 Hanzi + 5 fullwidth punctuation `）：，，。`) and a 93-character 2-line clause, positioned above a lower section title `TEXT` at `ΔY = 2926.68` (`Y = 5213.22`, top `5382.45`), alongside a stale `encoder_version = 5` SQLite cache row.
- **Mathematical & Rendering Invariants**:
  - `decode_mtext` distinguishes uppercase `\F...;` (`InlineStyle.font_is_shx = true`) from lowercase `\f...;` (`font_is_shx = false`) with `{...}` scope restoration while preserving `|b0|b1|i0|i1` and safely ignoring `|c134`/`|p34`.
  - `ResolvedSpanFont::resolve` splits comma `primary,bigfont` SHX pairs (inheriting `base.font_file` / `base.bigfont_file` when either side is empty) and routes extensionless SHX overrides (`\F...;`, `.shx`, `shx_pool`, or known SHX stems) through `resolve_shx` (`em_scale = 1.0`, `|basis_v| == 169.23`, `"SimHei"`/`"FangSong"` BigFont hints, narrow `0.5628 H` Latin), eliminating the `1.40x` (`256/183`) unknown-TrueType inflation while preserving lowercase TrueType `\fSimSun|b1|i0;` Cap-Height metrics and extensionless `\FArial;` TrueType routing.
  - Unmounted, non-GB-narrow standard Chinese BigFonts (`hztxt`/`tssdchn`/`khz*`) apply `BIGFONT_PUNCT_ADVANCE_NORM = 80 / 127 H` to fullwidth CJK punctuation identically across `wrap_mtext_block_with_measure`, `measure_paragraph_width_with_style`, `TXT0` sub-runs (splitting `basis_u` on scale transitions for 1:1 WebGL2 parity), and `CHR0` boxes — keeping pure TrueType (`R04`/`R18`), GB narrow (`R17`), mounted Tier-1 `.shx`, and `parallel_determinism` `XXH3-64` golden hashes 100% untouched.
  - The 9 paragraphs wrap strictly into **10** monotonically decreasing baseline rows (`bottom_y ≈ 5601.47`), leaving `~1.3 H` of clean clearance above the lower section title (`0` `TXT0`/`SRH0` hits in `[0.0 .. 5400.0]`, `0` non-background pixels in the WebGL2 inter-section gap band, `Ctrl+F` search hits, and `0` console/page errors), and stale `encoder_version = 5` layouts auto-upgrade to `CURRENT_XCF_ENCODER_VERSION = 6` on `/xcf` request.

### `R24` — `Sheet` Schedule-Table Style-Aware Per-Line Cell Text Fitting & `EmHeight` Registration (`encoder_version = 7`)
- **Input Conditions**:
  - A parameterized `Sheet` schedule table (`ver = 4/5`, `scale = 150.0`, `col_w = 43.0 -> 6450.0`, `row_h = 7.0 -> 1050.0`, `margin_ratio = 0.20 -> pad = 150.0`, `avail_w = 6150.0`, `text_h = 5.0 -> 750.0`) referencing both an SHX+BigFont style (`SIMPLEX` + `HZTXT`, `width_factor = 0.80`) and a TrueType style (`SimHei` via `style_meta`), populated with 19-char mixed CJK+ASCII parens (`"穿低压流体输送用焊接钢管(钢导管)敷设"`), 12-char digits+`℃`+Hanzi (`"280℃动作的常闭防烟阀"`), 24-char ASCII spec (`"C-02A, 100X100 - 100X100"`), short 2-char label (`"弯通"`), multi-line cells, ultra-long 28-char CJK cells, and TrueType `SimHei` schedule rows, alongside a stale `encoder_version = 6` SQLite cache row.
- **Mathematical & Rendering Invariants**:
  - `expand_document_custom_entities` clones `doc.style_meta` into `snapshot_doc` and registers `AecClassKind::Sheet` `Text` handles in `doc.em_height_text_handles`, ensuring TrueType-styled schedule cells render at exact `1.0 em` (`|basis_v| == 750.0`, never inflated `~1.44x` by `CapHeight`).
  - `emit_cell_text` decodes each cell line via `decode_single_line_text_for_font` and computes its style-aware pre-`width_factor` normalized advance (exact `xcad-simplex` SHX glyph advances + narrow Latin/BigFont space/GB-narrow/compact-punct/TrueType half-width metrics) per line, compressing `line_wf` to fit `avail_w` (floor `0.20` for CJK lines, preserving `0.35` for pure-ASCII lines, and never stretching short labels above `base_wf`).
  - Across `XCF1` (`TXT0` + `LIN0` glyph strokes), `search.xcf` (`SRH0`/`CHR0`), and Chromium WebGL2 E2E, every cell's rendered span stays strictly inside `[x_left + pad, x_right - pad]` with `0` pixels crossing vertical column grid borders into adjacent columns, `Ctrl+F` finds all rows cleanly, and stale `encoder_version = 6` layouts auto-upgrade to `CURRENT_XCF_ENCODER_VERSION = 7`.

### `R25` — Keyhole Inverted `SPATIAL_FILTER` Unwrapping, `HATCH flag = 33` Multi-Island & Open-Gap Rejection, Proxy Color Lock (`encoder_version = 8`)
- **Input Conditions**:
  - A CAD drawing containing an `INSERT` clipped by a keyhole-encoded `SPATIAL_FILTER` (`>= 7` vertices with `>= 4` outer `±1e10` infinity-box vertices bridged to a finite interior hole contour) under `$XCLIPFRAME = 1` and `2`;
  - A non-polyline derived `HATCH` (`flag = 33`) containing two disjoint closed islands alongside an unclosed dangling wall-segment chain (`gap > max(0.05, 1.0e-3 * perimeter)`);
  - A custom entity carrying `proxy_graphics` with explicit `0x0E` (`ACI 1` red) and `0x16` (`TrueColor`) color overrides hosted on an `ACI 7` parent layer;
  - A stale `encoder_version = 7` SQLite cache row.
- **Mathematical & Rendering Invariants**:
  - `unwrap_keyhole_spatial_filter` strips the `±1e10` outer frame and closing slit duplicate, toggles `inverted = true`, emits only finite `$XCLIPFRAME` borders, keeps `HEAD.wcs_extents` tightly finite (`span < 3000`), preserves exterior block geometry, and clips interior hole geometry (`0` leaked primitives / `0` non-background pixels inside the hole).
  - `chain_hatch_loop_multi_cycles` extracts both closed islands as independent `CadHatchLoop` entries while discarding the unclosed dangling wall chain (`0` cross-drawing forced-closure triangles).
  - Proxy sub-entities with explicit non-`ACI 7` colors emit `LINE_FLAG_ACI7 == 0` / `TRI_FLAG_ACI7 == 0` and preserve exact explicit RGBA under an `ACI 7` parent layer.
  - Stale `encoder_version = 7` caches auto-upgrade to `CURRENT_XCF_ENCODER_VERSION = 8` on request.

### `R26` — `MTEXT` `\px` vs `\p` Paragraph Indent/Tabs, `AecMText` `align_mode 10..12` & `line_gap`, 5-Port `PipeFitting` & 18-Layout Wheel Scroll
- **Input Conditions**:
  - `MTEXT` entities carrying both AutoCAD height-multiple `\pxi-2,l3,t5;` and world-unit `\pi-1000,l1500,t500;` (`H = 500`, `rect_width = 5000`) hanging indents and inline tab stops;
  - `AecMText` entities with `align_mode ∈ {10, 11, 12}` (Baseline Left/Center/Right) and `line_gap > 0`, plus single-line `AecText` with `align_mode ∈ {11, 12}`;
  - Multi-port `PipeFitting` entities with `4` horizontal ports and a `5th` vertical riser port (`|dz| > 0.7`);
  - An 18+ layout drawing exercised with vertical mouse-wheel events on `AppTopbar`'s overflowing layout tablist.
- **Mathematical & Rendering Invariants**:
  - Both `\pxi-2,l3,t5;` and `\pi-1000,l1500,t500;` (`H = 500`) place row `0` at $X_0 = 500.0$ and wrapped continuation rows at $X_{\text{wrap}} = 1500.0$ (`< 1e-3` error), advance inline `\t` to the next resolved tab stop / hanging-indent margin, and remain searchable in `SRH0`.
  - `AecMText` `align_mode 10..12` maps to Top-Left/Center/Right with perpendicular $+h$ shift so row `0` sits strictly on the baseline and subsequent rows step down by exact $\Delta Y = h + \text{line\_gap}$.
  - 4-port `PipeFitting` emits 4 branches + 4 perpendicular cross-flange ticks; 5th-port `|dz| > 0.7` adds a centered vertical riser circle of radius `0.6 * r_scale`.
  - Vertical wheel events (`|deltaY| > |deltaX|`) on overflowing `AppTopbar` layout tablists scroll horizontally (`scrollLeft > 0`) in live Chromium.

### `R27` — `OLE2FRAME` Offline Vector/Raster Rendering, Bit-7 `LITERAL_COLOR` Three-Theme Protection & `v8 -> v9` Embedded Raster Auto-Upgrade (`encoder_version = 9`)
- **Input Conditions**:
  - Binary DWG (`fixedType == 74`, both `R2000` and `R2010`/`R2018` ending with `unknown: RC = 0x03` LSB-1) and DXF `OLE2FRAME` (`70`, `310` hex chunks, `10/11` fallback corners) carrying:
    1. An outer `128 B` `0x5580`/`0x5581` 4-corner header (both canonical `0x02` and 8-byte aligned `0x10` corner layouts) + `[MS-CFB]` v3/v4 container with `"WMFC"` multi-chunk `[MS-EMF]` table (`PATCOPY` `#DCE6F1` cell shading, `#000000` gridlines, UTF-16LE CJK + ASCII text);
    2. An Aldus Placeable `[MS-WMF]` table with GBK CJK text;
    3. A headerless 24-bit `BITMAPINFOHEADER` DIB inside `[MS-CFB]` `"CONTENTS"` (and a stale `encoder_version = 8` SQLite cache row with zero pre-bound raster refs).
- **Mathematical & Rendering Invariants**:
  - `raw_type_has_r2007_strings(74) == false` guarantees R2007+ binary DWG `OLE2FRAME` streams ending in `0x03` never suffer false string-stream truncation.
  - Pure-Rust `#![forbid(unsafe_code)]` `[MS-CFB]` (with `visited_sectors` cycle protection) + bounded `[MS-WMF]`/`[MS-EMF]`/`"WMFC"` GDI VM + DIB-to-BMP synthesizer decode all 3 variants within `32 MiB`/entity and `128 MiB`/drawing caps.
  - `XCF1` emits `#FFFFFF` paper backing `TRI0` -> shading `TRI0` -> `IMG0` -> strokes `LIN0` -> TrueType `TXT0` + `SRH0`/`CHR0` with Bit-7 `*_FLAG_LITERAL_COLOR` (`0x80`) set and `*_FLAG_ACI7` strictly `0`, preserving literal white paper, colored shading, black ink, and orange raster pixels unchanged across `dark`, `gray`, and `light` themes while supporting `Ctrl+F` search.
  - Both fresh upload and `v8 -> v9` background auto-upgrade automatically persist extracted embedded rasters into `PackStore` `VolumeKind::RASTER` and bind `xcad_rev_raster_refs` + `xcad_rev_raster_access`, achieving `missingImages == []` and HTTP `200` on `/api/v1/drawings/:doc_id/images/:hash`.

### `R28` — `$O(k)` Hybrid Proxy Gate & Standard ODA Core 13 Architectural Classes (`encoder_version = 10`)
- **Input Conditions**:
  - Dual-channel synthetic DWG (`AC1032` / R2018+) and DXF `ACAD_PROXY_ENTITY` payloads carrying `StandardAecClassKind` Core 13 Architectural entities (`Arrow` including 0-vertex `EmptyBySpec` shell, `Wall` straight & curved clipped by hosted `Opening`, `Column` with concrete fill & holes, `AxisLabel`, `SymbElevation`, `Text` with `^U`/`^D`, `MText` with exact `line_gap`, `MultiLeader`, `Dimension`, `Sheet` with `corner_mode 0..=4` and `grow_dir`, polymorphic `Space` with shoelace area, and `DrawingName`), paired with both drawable (`0x07` polygon) proxy streams and `0x13`-only `SelectionMarker` shells.
- **Mathematical & Rendering Invariants**:
  - `has_drawable_proxy_graphics` routes `0x07` drawable streams through `ProxyGraphicsDecoder` fast-path and bypasses `0x13`-only shells directly to `StandardOdaEngine` (with `force_parametric = true` bypassing proxy fast-path for golden audits).
  - All 13 Core Architectural decoders achieve exact 3-stream zero-remainder (`data_bits_left == 0 && str_bits_left == 0`), 0-vertex `Arrow` returns `EmptyBySpec` (`0` primitives), hosted `Opening` clips `Wall` spans cleanly (including hybrid mode), and `SRH0`/`Ctrl+F` indexes `Opening`, `AxisLabel`, `SymbElevation`, `Sheet`, and `Space` labels cleanly in WebGL2.

### `R29` — Standard ODA Core 7 MEP Classes, `rstar` MEP Crossing Breaks, Multi-Port `PipeFitting` & `v9 -> v10` Auto-Upgrade (`encoder_version = 10`)
- **Input Conditions**:
  - Synthetic standard ODA payloads covering all Core 7 MEP classes (`PlumbingFitting` single/double-line + vertical riser, `PlumbingPipe` `imp=0` horizontal + `imp=1` vertical riser circle + `imp=2` 270° riser break arc, `HvacDuct` `imp=0` straight + `imp=1` GB/T 50114 vertical shaft riser + `imp=2` multi-segment, `HvacDuctFitting` normal + zero-size degenerate `Unhandled` guard, `HvacDuctFlange` horizontal + vertical, `HvacPipeFitting` `imp=8` VRF refrigerant branch equilateral triangle + 2 outlet stubs, and `HvacLabel` `imp=0` duct callout), crossing horizontal pipes/ducts at `|dZ| > 1e-3`, multi-port sub-reader `AecClassKind::PipeFitting`, and a stale `encoder_version = 9` SQLite cache row.
- **Mathematical & Rendering Invariants**:
  - All 7 Core MEP decoders achieve exact 3-stream zero-remainder (`data_bits_left == 0 && str_bits_left == 0`); zero-size degenerate `HvacDuctFitting` returns `Unhandled` (`0` primitives at origin); crossing horizontal `PlumbingPipe` / `HvacDuct` segments break/dash lower crossings via `rstar` R-Tree (`HIDDEN` linetype auto-registered); `HvacLabel` duct callouts are searchable via `SRH0`/`Ctrl+F`; and stale `encoder_version = 9` caches auto-upgrade to `CURRENT_XCF_ENCODER_VERSION = 10` on request.

### `R30` — Full 54-Class Standard ODA Coverage (`G1` 15 + `G2` 12 + `G3` 7), Zero-Extents-Pollution Guards & `v10 -> v11` Auto-Upgrade (`encoder_version = 11`)
- **Input Conditions**:
  - Synthetic standard ODA payloads (using `0x13`-only `SelectionMarker` proxy shells so every entity routes through the native 54-class engine) covering all +34 extended classes:
    - **G1 Standalone Arch (9)**: `BlockInsert` (raw `scale_3d` without `EntityBase.scale` multiplication), `DrawingIndex`, `RectStair` (`display_flags = 0x400` `"上R30"`/`"下R30"` gate), `CutLine` (midpoint Z-break kinks), `IndexPointer`, `LineStair`, `SectionMark`, `PromptSymbol`, `NorthThumb`;
    - **G1 Dual-Mode MEP (6)**: `HvacDuctValve` (`"FD-R30"`), `HvacTerminal`, `HvacWaterEquipment` (all `imp 0..=9` subtype tails), `PlumbingEquipment`, `PlumbingValve`, `HvacAxialFan` (linked block pose + GB/T 50114/50106 parametric fallback);
    - **G2 Shared-Kernel Derived (12)**: `CircleWall` (polar `Opening` cutout subtraction + radial jamb caps), `PolyWall`, `SectWall`, `SectSlab`, `SectBeam`, `ArcStair`, `CurveStair`, `LockedInsert` (case-insensitive `block_name` lookup), `MepPipeFlange`, `HvacFlange`, `PlumbingPipeFlange`, `HvacValve`;
    - **G3 Non-Graphical Shells (7)** (`ObjectDict`, `SettingDict`, `MaterialDict`, `FloorDef` at `[1e7, 1e7, 0]`, `HvacAuxiliaryGraph`, `MepPipeEquipmentBase`, `MepPipeNodeBase`) plus an unregistered unknown no-proxy class at `[-1e7, -1e7, 0]`, and a stale `encoder_version = 10` SQLite cache row.
- **Mathematical & Rendering Invariants**:
  - Every single one of the 34 new classes decodes with exact 3-stream zero-remainder (`data_bits_left == 0 && str_bits_left == 0`); all 7 G3 shells return `EmptyBySpec` (`0` primitives) and unknown no-proxy shells emit `0` fake boxes.
  - `HEAD.wcs_extents` stays tightly bounded around the `[0..15000]` scene (`span < 25,000`, zero `±1e7` pollution), `CircleWall` opening gap has `0` yellow pixels in WebGL2, `Ctrl+F` finds `"R30_IDX"`, `"FD-R30"`, and `"上R30"`, and stale `encoder_version = 10` caches auto-upgrade to `CURRENT_XCF_ENCODER_VERSION = 11`.

---

## Running the Regression Suite

```bash
# Layer 1: DWG/DXF container, vectorizer, SDK & AEC unit/integration tests
cargo nextest run -p xcad-dwg-sandbox --lib
cargo nextest run -p xcad-vectorizer --lib
cargo nextest run --package xcad-vectorizer --test qa_viewing_parity
cargo nextest run --package xcad-dwg-sandbox --test aec_qa_parity
pnpm --filter @xcad/sdk test

# Layer 2: Full xcad-server HTTP + PackStore + XCF1 + SRH0 regression suite
cargo nextest run --package xcad-server --test dwg_viewing_regression

# Layer 3: Real-browser Chromium WebGL2 E2E regression suite
node e2e/run-e2e.mjs e2e/dwg-viewing-regression.spec.ts

# Original-IP & repository gate verification
pnpm test:gates
```
