; xCAD Original Metric ISO & JIS Hatch Pattern Library
; License: Apache-2.0 OR CC0-1.0
; Authored originally for xCAD from public metric geometric stepping standards (ISO 128-20 / JIS).
; Syntax:
;   *PATTERN_NAME, Description
;   angle_deg, origin_x, origin_y, delta_x, delta_y [, dash_1, dash_2, ...]

*XCAD_ISO_DASH, ISO metric dashed pattern (12mm dash / 3mm gap)
0, 0,0, 0,5.0, 12.0,-3.0

*XCAD_ISO_DASH_SPACE, ISO metric spaced dash pattern (12mm dash / 18mm gap)
0, 0,0, 0,5.0, 12.0,-18.0

*XCAD_ISO_LONG_DASH_DOT, ISO metric long-dash dot pattern
0, 0,0, 0,5.0, 24.0,-3.0,0,-3.0

*XCAD_ISO_LONG_DASH_2DOT, ISO metric long-dash double-dot pattern
0, 0,0, 0,5.0, 24.0,-3.0,0,-3.0,0,-3.0

*XCAD_ISO_LONG_DASH_3DOT, ISO metric long-dash triple-dot pattern
0, 0,0, 0,5.0, 24.0,-3.0,0,-3.0,0,-3.0,0,-3.0

*XCAD_ISO_DOT, ISO metric dot pattern (3mm pitch)
0, 0,0, 0,5.0, 0,-3.0

*XCAD_ISO_LONG_DASH_SHORT_DASH, ISO metric long-dash short-dash pattern
0, 0,0, 0,5.0, 24.0,-3.0,6.0,-3.0

*XCAD_ISO_LONG_DASH_2SHORT_DASH, ISO metric long-dash double-short-dash pattern
0, 0,0, 0,5.0, 24.0,-3.0,6.0,-3.0,6.0,-3.0

*XCAD_ISO_DASH_DOT, ISO metric dash-dot pattern
0, 0,0, 0,5.0, 12.0,-3.0,0,-3.0

*XCAD_ISO_2DASH_DOT, ISO metric double-dash dot pattern
0, 0,0, 0,5.0, 12.0,-3.0,12.0,-3.0,0,-3.0

*XCAD_ISO_DASH_2DOT, ISO metric dash double-dot pattern
0, 0,0, 0,5.0, 12.0,-3.0,0,-3.0,0,-3.0

*XCAD_ISO_2DASH_2DOT, ISO metric double-dash double-dot pattern
0, 0,0, 0,5.0, 12.0,-3.0,12.0,-3.0,0,-3.0,0,-3.0

*XCAD_ISO_DASH_3DOT, ISO metric dash triple-dot pattern
0, 0,0, 0,5.0, 12.0,-3.0,0,-3.0,0,-3.0,0,-3.0

*XCAD_ISO_2DASH_3DOT, ISO metric double-dash triple-dot pattern
0, 0,0, 0,5.0, 12.0,-3.0,12.0,-3.0,0,-3.0,0,-3.0,0,-3.0

*XCAD_JIS_LC_20, Metric 45-degree alternating continuous and chain lines (20mm pitch)
45, 0,0, 0,20.0
45, 14.14213562,0, 0,20.0, 16.0,-4.0,4.0,-4.0

*XCAD_JIS_STN_1E, Metric 45-degree paired stone hatch with stipple dots
45, 0,0, 0,10.0
45, 4.24264069,0, 0,10.0
45, 9.89949494,0, 3.0,10.0, 0,-6.0

*XCAD_JIS_WOOD, Metric horizontal wood grain lines and staggered dashes
0, 0,0, 0,6.0
0, 0,2.0, 5.0,6.0, 8.0,-4.0
0, 2.5,4.0, 4.0,6.0, 6.0,-6.0
