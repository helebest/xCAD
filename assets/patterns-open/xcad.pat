; xCAD Original Hatch Pattern Library (Modular General & Architectural)
; License: Apache-2.0 OR CC0-1.0
; Authored originally for xCAD from first-principles Euclidean geometry.
; Syntax:
;   *PATTERN_NAME, Description
;   angle_deg, origin_x, origin_y, delta_x, delta_y [, dash_1, dash_2, ...]

*XCAD_DIAG45, 45-degree uniform parallel hatch
45, 0,0, 0,0.125

*XCAD_DIAG_PAIR45, Paired 45-degree banded hatch
45, 0,0, 0,0.375
45, 0.1767766953,0, 0,0.375

*XCAD_ALT_DASH45, Alternating continuous and dashed 45-degree hatch
45, 0,0, 0,0.25
45, 0.1767766953,0, 0,0.25, 0.125,-0.0625

*XCAD_GROUP4_45, Four-line banded 45-degree hatch
45, 0,0, 0,0.75
45, 0.1767766953,0, 0,0.75
45, 0.3535533906,0, 0,0.75
45, 0.5303300859,0, 0,0.75

*XCAD_BAND_DASH45, Continuous and double-dash alternating 45-degree hatch
45, 0,0, 0,0.25
45, 0.1767766953,0, 0,0.25, 0.375,-0.0625,0.125,-0.0625

*XCAD_MARBLE_45, Continuous and staggered-dash 45-degree hatch
45, 0,0, 0,0.125
45, 0.0883883476,0, 0,0.25, 0.125,-0.125

*XCAD_CROSS45, Orthogonal 45/135-degree crosshatch
45, 0,0, 0,0.125
135, 0,0, 0,0.125

*XCAD_ALUM_45, Continuous 45-degree with dashed 135-degree crosshatch
45, 0,0, 0,0.125
135, 0,0, 0,0.125, 0.25,-0.125

*XCAD_GRID_ORTHO, Orthogonal 0/90-degree square grid
0, 0,0, 0,0.125
90, 0,0, 0,0.125

*XCAD_GRID_TRI60, Three-way 0/60/120-degree triangular grid
0, 0,0, 0,0.125
60, 0,0, 0,0.125
120, 0,0, 0,0.125

*XCAD_DOT_MATRIX, Staggered uniform dot stipple
0, 0,0, 0.03125,0.0625, 0,-0.0625

*XCAD_DASH_STAGGER, Staggered horizontal dash pattern
0, 0,0, 0.125,0.125, 0.125,-0.125

*XCAD_PARALLEL_HORIZ, Horizontal parallel lines
0, 0,0, 0,0.125

*XCAD_CROSS_PLUS, Staggered plus-sign grid
0, 0,0, 0.25,0.25, 0.125,-0.375
90, 0.0625,-0.0625, 0.25,0.25, 0.125,-0.375

*XCAD_DIAG_BSLASH, 135-degree uniform parallel hatch
135, 0,0, 0,0.125

*XCAD_HEX_HONEYCOMB, Regular hexagonal honeycomb mesh (side = 0.125)
0, 0,0, 0.1875,0.1082531755, 0.125,-0.25
120, 0,0, 0.1875,0.1082531755, 0.125,-0.25
60, 0.125,0, 0.1875,0.1082531755, 0.125,-0.25

*XCAD_TRIANGLE_MESH, Equilateral triangle tessellation (side = 0.1875)
0, 0,0, 0.1875,0.1623797632, 0.1875,-0.1875
60, 0,0, 0.1875,0.1623797632, 0.1875,-0.1875
120, 0.1875,0, 0.1875,0.1623797632, 0.1875,-0.1875

*XCAD_SQUARE_TILE, Spaced square tile grid
0, 0,0, 0,0.1875, 0.125,-0.0625
90, 0,0, 0,0.1875, 0.125,-0.0625
0, 0,0.125, 0,0.1875, 0.125,-0.0625
90, 0.125,0, 0,0.1875, 0.125,-0.0625

*XCAD_ZIGZAG_WAVE, 45/135-degree sawtooth zigzag wave
45, 0,0, 0.1767766953,0.1767766953, 0.1767766953,-0.1767766953
135, 0.25,0, 0.1767766953,0.1767766953, 0.1767766953,-0.1767766953

*XCAD_BRICK_STD, Running-bond architectural brick module (8 x 2.667)
0, 0,0, 0,2.6666667
90, 0,0, 2.6666667,4.0, 2.6666667,-2.6666667

*XCAD_BLOCK_8X16, Running-bond 8x16 concrete masonry unit
0, 0,0, 0,8.0
90, 0,0, 8.0,8.0, 8.0,-8.0

*XCAD_CONCRETE_AGG, Concrete triangular aggregate and stipple dots
15, 0,0, 0,12.0, 2.0,-10.0
135, 1.93185165,0.51763809, 0,12.0, 2.0,-10.0
255, 0.51763809,1.93185165, 0,12.0, 2.0,-10.0
45, 6.0,5.0, 0,12.0, 1.8,-10.2
165, 7.27279221,6.27279221, 0,12.0, 1.8,-10.2
285, 5.53412516,6.73866705, 0,12.0, 1.8,-10.2
0, 3.0,3.5, 4.0,6.0, 0,-5.5
0, 1.5,8.5, 5.0,6.0, 0,-6.5
0, 8.5,2.0, 3.5,6.0, 0,-5.0

*XCAD_SHINGLE_SHAKE, Architectural roof shake staggered courses
0, 0,0, 0,10.0
90, 0,0, 10.0,6.0, 10.0,-20.0
90, 4.0,10.0, 10.0,8.0, 10.0,-20.0

*XCAD_SAND_STIPPLE, Fine stipple dots for sand and plaster
0, 0,0, 0.5,1.0, 0,-1.5
0, 0.35,0.45, 0.7,1.2, 0,-1.8
0, 0.85,0.8, 0.4,1.1, 0,-1.6

*XCAD_EARTH_SOIL, Alternating 45/135-degree soil triple-bar blocks
45, 0,0, 0.3535533906,0.3535533906, 0.3535533906,-0.3535533906
45, 0.125,0, 0.3535533906,0.3535533906, 0.3535533906,-0.3535533906
45, 0.25,0, 0.3535533906,0.3535533906, 0.3535533906,-0.3535533906
135, 0.5,0, 0.3535533906,0.3535533906, 0.3535533906,-0.3535533906
135, 0.625,0, 0.3535533906,0.3535533906, 0.3535533906,-0.3535533906
135, 0.75,0, 0.3535533906,0.3535533906, 0.3535533906,-0.3535533906

*XCAD_GRAVEL_STONES, Faceted gravel stone tessellation
0, 0,0, 0.5,0.75, 0.3,-0.7
60, 0.3,0, 0.5,0.75, 0.25,-0.75
120, 0.425,0.21650635, 0.5,0.75, 0.28,-0.72
15, 0.1,0.4, 0.4,0.75, 0.2,-0.8

*XCAD_GRASS_TUFTS, Radiating three-blade grass tufts
90, 0,0, 0.5,0.5, 0.2,-0.8
60, 0,0, 0.5,0.5, 0.2,-0.8
120, 0,0, 0.5,0.5, 0.2,-0.8

*XCAD_INSULATION_BAT, Batt insulation chevron zigzag
60, 0,0, 0.25,0.4330127019, 0.5,-0.5
120, 0.5,0, 0.25,0.4330127019, 0.5,-0.5

*XCAD_PLAST_BAND, Paired plastic diagonal hatch with intermittent dashes
45, 0,0, 0,0.5
45, 0.1767766953,0, 0,0.5, 0.25,-0.125

*XCAD_CLAY_MASONRY, Alternating continuous and dashed horizontal courses
0, 0,0, 0,0.25
0, 0,0.125, 0.25,0.25, 0.25,-0.25

*XCAD_CORK_GRAIN, Staggered diagonal cork grain texture
45, 0,0, 0.125,0.1875, 0.15,-0.15
135, 0.1,0.05, 0.125,0.1875, 0.08,-0.22
