//! Behavioral parity tests for AEC custom entity decoding, layout, and rendering.

use xcad_dwg_sandbox::aec::cipher::derive_key_schedule;
use xcad_dwg_sandbox::{
    encoding_from_dwgcodepage, expand_custom_entity, expand_document_custom_entities, AecClassKind,
    CadCustomEntity, CadDocument, CadEntity, CadEntityCommon, CadEntityKind, CadLayout,
    CadTextStyle,
};

struct BitWriter {
    data_buf: Vec<u8>,
    data_bits: usize,
    str_buf: Vec<u8>,
    str_bits: usize,
    dwg_version_code: u16,
    codepage_enc: &'static xcad_dwg_sandbox::Encoding,
    handles: Vec<u64>,
}

#[allow(dead_code)]
impl BitWriter {
    fn new(dwg_version_code: u16, codepage: &str) -> Self {
        Self {
            data_buf: Vec::new(),
            data_bits: 0,
            str_buf: Vec::new(),
            str_bits: 0,
            dwg_version_code,
            codepage_enc: encoding_from_dwgcodepage(codepage),
            handles: Vec::new(),
        }
    }

    fn push_bit_to(buf: &mut Vec<u8>, bit_len: &mut usize, bit: u8) {
        if (*bit_len).is_multiple_of(8) {
            buf.push(0);
        }
        if (bit & 1) != 0 {
            let idx = *bit_len >> 3;
            let shift = 7 - (*bit_len & 7);
            buf[idx] |= 1u8 << shift;
        }
        *bit_len += 1;
    }

    fn push_bits_to(buf: &mut Vec<u8>, bit_len: &mut usize, val: u32, n: usize) {
        for i in (0..n).rev() {
            Self::push_bit_to(buf, bit_len, ((val >> i) & 1) as u8);
        }
    }

    fn push_rc_to(buf: &mut Vec<u8>, bit_len: &mut usize, v: u8) {
        Self::push_bits_to(buf, bit_len, u32::from(v), 8);
    }

    fn push_rs_to(buf: &mut Vec<u8>, bit_len: &mut usize, v: u16) {
        let [lo, hi] = v.to_le_bytes();
        Self::push_rc_to(buf, bit_len, lo);
        Self::push_rc_to(buf, bit_len, hi);
    }

    fn push_bs_to(buf: &mut Vec<u8>, bit_len: &mut usize, v: u16) {
        if v == 0 {
            Self::push_bits_to(buf, bit_len, 2, 2);
        } else if v == 256 {
            Self::push_bits_to(buf, bit_len, 3, 2);
        } else if v < 256 {
            Self::push_bits_to(buf, bit_len, 1, 2);
            Self::push_rc_to(buf, bit_len, v as u8);
        } else {
            Self::push_bits_to(buf, bit_len, 0, 2);
            Self::push_rs_to(buf, bit_len, v);
        }
    }

    fn write_bit(&mut self, b: u8) {
        Self::push_bit_to(&mut self.data_buf, &mut self.data_bits, b);
    }

    fn write_bits(&mut self, val: u32, n: usize) {
        Self::push_bits_to(&mut self.data_buf, &mut self.data_bits, val, n);
    }

    fn write_rc(&mut self, v: u8) {
        Self::push_rc_to(&mut self.data_buf, &mut self.data_bits, v);
    }

    fn write_rs(&mut self, v: u16) {
        Self::push_rs_to(&mut self.data_buf, &mut self.data_bits, v);
    }

    fn write_rl(&mut self, v: u32) {
        self.write_rs((v & 0xFFFF) as u16);
        self.write_rs((v >> 16) as u16);
    }

    fn write_rd(&mut self, v: f64) {
        for b in v.to_le_bytes() {
            self.write_rc(b);
        }
    }

    fn write_bs(&mut self, v: u16) {
        Self::push_bs_to(&mut self.data_buf, &mut self.data_bits, v);
    }

    fn write_bl(&mut self, v: i32) {
        if v == 0 {
            self.write_bits(2, 2);
        } else if (0..256).contains(&v) {
            self.write_bits(1, 2);
            self.write_rc(v as u8);
        } else {
            self.write_bits(0, 2);
            self.write_rl(v as u32);
        }
    }

    fn write_bd(&mut self, v: f64) {
        if v == 0.0 && v.to_bits() == 0 {
            self.write_bits(2, 2);
        } else if v == 1.0 {
            self.write_bits(1, 2);
        } else {
            self.write_bits(0, 2);
            self.write_rd(v);
        }
    }

    fn write_2rd(&mut self, p: [f64; 2]) {
        self.write_rd(p[0]);
        self.write_rd(p[1]);
    }

    fn write_3bd(&mut self, p: [f64; 3]) {
        self.write_bd(p[0]);
        self.write_bd(p[1]);
        self.write_bd(p[2]);
    }

    fn write_string(&mut self, s: &str) {
        if self.dwg_version_code >= 27 {
            let mut units: Vec<u16> = s.encode_utf16().collect();
            units.push(0);
            Self::push_bs_to(&mut self.str_buf, &mut self.str_bits, units.len() as u16);
            for u in units {
                Self::push_rs_to(&mut self.str_buf, &mut self.str_bits, u);
            }
        } else {
            let (cow, _, _) = self.codepage_enc.encode(s);
            let mut bytes = cow.into_owned();
            bytes.push(0);
            self.write_bs(bytes.len() as u16);
            for b in bytes {
                self.write_rc(b);
            }
        }
    }

    fn push_handle(&mut self, h: u64) {
        self.handles.push(h);
    }

    fn write_curve_loop_2d(&mut self, is_closed: bool, verts: &[([f64; 2], f64)]) {
        self.write_rc(u8::from(is_closed));
        self.write_bs(verts.len() as u16);
        for &(pt, bulge) in verts {
            self.write_2rd(pt);
            self.write_bd(bulge);
        }
    }

    fn write_basic_header(&mut self, unit_scale: f64) {
        self.write_rc(2); // kernel_ver = 2
        self.write_bd(unit_scale);
    }

    fn finish(&self, kind: AecClassKind) -> CadCustomEntity {
        let mut combined = self.data_buf.clone();
        let mut total_bits = self.data_bits;
        let mut has_string_stream = false;
        let mut str_start_bit = 0usize;
        let mut str_end_bit = 0usize;

        if self.dwg_version_code >= 27 && self.str_bits > 0 {
            has_string_stream = true;
            str_start_bit = total_bits;
            for bit_idx in 0..self.str_bits {
                let b = (self.str_buf[bit_idx >> 3] >> (7 - (bit_idx & 7))) & 1;
                Self::push_bit_to(&mut combined, &mut total_bits, b);
            }
            str_end_bit = total_bits;
            let len_bits = (str_end_bit - str_start_bit) as u32;
            if len_bits < 0x8000 {
                Self::push_rs_to(&mut combined, &mut total_bits, len_bits as u16);
            } else {
                let hi = ((len_bits >> 15) & 0x7FFF) as u16;
                let lo = ((len_bits & 0x7FFF) | 0x8000) as u16;
                Self::push_rs_to(&mut combined, &mut total_bits, hi);
                Self::push_rs_to(&mut combined, &mut total_bits, lo);
            }
            Self::push_bit_to(&mut combined, &mut total_bits, 1);
        }

        CadCustomEntity {
            dxf_class_name: kind.canonical_dxf_name().to_string(),
            dwg_version_code: self.dwg_version_code,
            original_data_format: 0,
            proxy_graphics: Vec::new(),
            entity_bits: combined,
            num_entity_bits: total_bits as u32,
            has_string_stream,
            str_start_bit: str_start_bit as u32,
            str_end_bit: str_end_bit as u32,
            linked_handles: self.handles.clone(),
        }
    }
}

#[allow(dead_code)]
fn encode_cipher_scalar(plain: &str, sub_ver: u8, stamp: &str) -> String {
    let chars: Vec<char> = stamp.chars().collect();
    let k: u16 = if sub_ver >= 17 && chars.len() > 35 {
        let d4 = chars[4].to_digit(10).unwrap_or(0);
        let d16 = chars[16].to_digit(10).unwrap_or(0);
        let d30 = chars[30].to_digit(10).unwrap_or(0);
        ((d4 * 100 + d16 * 10 + d30) & 0xFF) as u16
    } else {
        0
    };
    let (key_base, key_xor) = derive_key_schedule(sub_ver, k);
    let mut units: Vec<u16> = plain.encode_utf16().collect();
    if sub_ver >= 17 {
        if !units.is_empty() {
            units.insert(1, u16::from(b'X'));
        }
        units.insert(0, u16::from(b'Y'));
    }
    if sub_ver >= 18 {
        units.insert(0, u16::from(b'Z'));
    }
    let xor_byte = (key_xor >> 8) & 0xFF;
    let mut out_units = Vec::with_capacity(units.len() * 2);
    for ch in units {
        let v = u32::from(ch ^ xor_byte);
        let q = (v / 26) as u16;
        let r = (v % 26) as u16;
        out_units.push(key_base.wrapping_add(q));
        out_units.push(key_base.wrapping_add(r));
    }
    String::from_utf16_lossy(&out_units)
}

fn wrap_custom(custom: CadCustomEntity) -> CadEntity {
    CadEntity {
        common: CadEntityCommon::default(),
        kind: CadEntityKind::CustomProxy(custom),
    }
}

fn build_aec_text(
    unit_scale: f64,
    style_id: u64,
    text: &str,
    height: f64,
    align_mode: u8,
    is_mtext: bool,
) -> CadEntity {
    let mut w = BitWriter::new(23, "ANSI_1252");
    w.write_basic_header(unit_scale);
    w.write_rc(2); // text_ver = 2 (< 3 -> sub_ver = 0)
    w.push_handle(style_id);
    w.write_string(text);
    w.write_3bd([100.0, 200.0, 0.0]);
    w.write_bd(height);
    w.write_bd(0.0); // rot
    w.write_rc(align_mode);
    w.write_rc(0); // mask_flags
    if is_mtext {
        w.write_rc(1); // m_ver = 1 (< 2 -> sub_ver = 0)
        w.write_bd(2000.0);
        w.write_bd(1000.0);
    }
    let kind = if is_mtext {
        AecClassKind::AecMText
    } else {
        AecClassKind::AecText
    };
    wrap_custom(w.finish(kind))
}

#[test]
fn slice1_aec_text_height_scale_style_inheritance_and_9grid_align() {
    let mut doc = CadDocument::new("dwg");
    doc.styles.push(CadTextStyle {
        name: "ArchNote".to_string(),
        font_file: "xcad-simplex.shx".to_string(),
        bigfont_file: String::new(),
        width_factor: 0.85,
        oblique_rad: 0.25,
    });
    doc.style_handle_names.insert(0x501, "archnote".to_string()); // intentionally lowercase to verify case-insensitive lookup

    let e_paper = build_aec_text(150_000.0, 0x501, "SCALE-TEST", 0.0035, 7, false);
    let e_bc = build_aec_text(100.0, 0x501, "BC-TEST", 3.5, 8, false);
    let e_br = build_aec_text(100.0, 0x501, "BR-TEST", 600.0, 9, false);
    let e_default = build_aec_text(100.0, 0, "DEF-TEST", 3.5, 0, false);
    let e_mtext = build_aec_text(150_000.0, 0x501, "MTEXT-SCALE", 0.0035, 1, true);

    doc.layouts.push(CadLayout {
        name: "Model".to_string(),
        block_name: "*Model_Space".to_string(),
        is_paper: false,
        tab_order: 0,
        entities: vec![e_paper, e_bc, e_br, e_default, e_mtext],
    });

    // End-to-end document expansion verifies snapshot_doc preserves doc.styles!
    expand_document_custom_entities(&mut doc);

    let ents = &doc.layouts[0].entities;
    assert_eq!(ents.len(), 5);

    // 1. Paper-height 0.0035 * unitScale 150000 => 525.0 mm, style inherited, align 7 => (0, 1)
    match &ents[0].kind {
        CadEntityKind::Text {
            height,
            width_factor,
            oblique_rad,
            horiz_align,
            vert_align,
            style,
            raw_text,
            ..
        } => {
            assert_eq!(raw_text, "SCALE-TEST");
            assert!(
                (*height - 525.0).abs() < 1e-6,
                "expected 0.0035 * 150000 = 525.0, got {height}"
            );
            assert!(style.eq_ignore_ascii_case("ArchNote"));
            assert!(
                (*width_factor - 0.85).abs() < 1e-6,
                "expected inherited width_factor 0.85, got {width_factor}"
            );
            assert!(
                (*oblique_rad - 0.25).abs() < 1e-6,
                "expected inherited oblique_rad 0.25, got {oblique_rad}"
            );
            assert_eq!((*horiz_align, *vert_align), (0, 1), "align 7 => BL (0, 1)");
        }
        other => panic!("expected Text, got {other:?}"),
    }

    // 2. align 8 => BC (1, 1), height 3.5 * 100 => 350.0
    match &ents[1].kind {
        CadEntityKind::Text {
            height,
            horiz_align,
            vert_align,
            ..
        } => {
            assert!((*height - 350.0).abs() < 1e-6);
            assert_eq!((*horiz_align, *vert_align), (1, 1), "align 8 => BC (1, 1)");
        }
        other => panic!("expected Text, got {other:?}"),
    }

    // 3. align 9 => BR (2, 1), height 600.0 >= 500.0 stays model-space 600.0
    match &ents[2].kind {
        CadEntityKind::Text {
            height,
            horiz_align,
            vert_align,
            ..
        } => {
            assert!(
                (*height - 600.0).abs() < 1e-6,
                "model-space height >= 500 must not be rescaled, got {height}"
            );
            assert_eq!((*horiz_align, *vert_align), (2, 1), "align 9 => BR (2, 1)");
        }
        other => panic!("expected Text, got {other:?}"),
    }

    // 4. style_id = 0 => fallback width_factor 0.7, oblique_rad 0.0, align 0 => (0, 0)
    match &ents[3].kind {
        CadEntityKind::Text {
            width_factor,
            oblique_rad,
            horiz_align,
            vert_align,
            ..
        } => {
            assert!((*width_factor - 0.7).abs() < 1e-6);
            assert!(oblique_rad.abs() < 1e-6);
            assert_eq!((*horiz_align, *vert_align), (0, 0));
        }
        other => panic!("expected Text, got {other:?}"),
    }

    // 5. MText paper height 0.0035 * 150000 => 525.0
    match &ents[4].kind {
        CadEntityKind::MText { height, .. } => {
            assert!(
                (*height - 525.0).abs() < 1e-6,
                "expected MText height 525.0, got {height}"
            );
        }
        other => panic!("expected MText, got {other:?}"),
    }

    // Also verify standalone expand_custom_entity sees doc.styles directly
    let out = expand_custom_entity(
        &build_aec_text(150_000.0, 0x501, "STANDALONE", 0.0035, 7, false),
        &doc,
    );
    assert_eq!(out.entities.len(), 1);
    assert!(!out.used_proxy_fallback);
}

#[test]
fn slice2_multileader_v4_v5_version_gate_signed_shelf_and_width_compression() {
    let mut doc = CadDocument::new("dwg");
    doc.styles.push(CadTextStyle {
        name: "LeaderStyle".to_string(),
        font_file: "xcad-simplex.shx".to_string(),
        bigfont_file: String::new(),
        width_factor: 0.90,
        oblique_rad: 0.0,
    });
    doc.style_handle_names
        .insert(0x601, "LeaderStyle".to_string());

    // 1. ml_ver = 4 (must NOT consume a sub_ver byte!), negative paper shelfLen (-20.0 -> -2000.0),
    //    symb ver=1 -> inherits style width_factor = 0.90 because shelf is wide enough for "AB".
    let mut w4 = BitWriter::new(23, "ANSI_1252");
    w4.write_basic_header(100.0);
    w4.write_rc(1); // SymbWithText ver=1
    w4.push_handle(0x601);
    w4.write_bd(3.5);
    w4.write_rc(4); // ml_ver = 4 (min_sub_ver = 5 -> NO sub_ver byte!)
    w4.write_rc(0); // ml_flags
    w4.write_2rd([5000.0, 1000.0]); // shelf_pt
    w4.write_bd(-20.0); // negative paper shelfLen -> -2000.0
    w4.write_rc(0); // align_or_rot
    w4.write_string("AB");
    w4.write_string("");
    w4.write_rc(1); // n_pts = 1
    w4.write_2rd([4500.0, 500.0]);
    w4.write_bd(1.5); // arrow_size
    w4.write_bd(1.0); // text_gap
    w4.write_rc(1); // arrow_type
    let out4 = expand_custom_entity(&wrap_custom(w4.finish(AecClassKind::MultiLeader)), &doc);
    assert!(!out4.used_proxy_fallback);
    assert!(
        out4.entities.iter().any(|e| matches!(
            &e.kind,
            CadEntityKind::Line { start, end }
                if (start[0] - 5000.0).abs() < 1e-6
                    && (start[1] - 1000.0).abs() < 1e-6
                    && (end[0] - 3000.0).abs() < 1e-6
                    && (end[1] - 1000.0).abs() < 1e-6
        )),
        "ml_ver=4 negative shelfLen=-20 at 1:100 must extend left to x=3000: {:?}",
        out4.entities
    );
    let txt4 = out4
        .entities
        .iter()
        .find_map(|e| match &e.kind {
            CadEntityKind::Text {
                width_factor,
                raw_text,
                ..
            } => Some((*width_factor, raw_text.as_str())),
            _ => None,
        })
        .expect("expected top text");
    assert_eq!(txt4.1, "AB");
    assert!(
        (txt4.0 - 0.90).abs() < 1e-6,
        "expected inherited style width_factor 0.90, got {}",
        txt4.0
    );

    // 2. Narrow explicit shelfLen (-10.0 -> -1000.0, avail = 800.0) with long text compresses wf into [0.40, 0.90)
    let mut w_narrow = BitWriter::new(23, "ANSI_1252");
    w_narrow.write_basic_header(100.0);
    w_narrow.write_rc(1);
    w_narrow.push_handle(0x601);
    w_narrow.write_bd(3.5);
    w_narrow.write_rc(4);
    w_narrow.write_rc(0);
    w_narrow.write_2rd([5000.0, 1000.0]);
    w_narrow.write_bd(-10.0); // shelf_len = -1000.0
    w_narrow.write_rc(0);
    w_narrow.write_string("LONG-LABEL-TEXT");
    w_narrow.write_string("");
    w_narrow.write_rc(1);
    w_narrow.write_2rd([4500.0, 500.0]);
    w_narrow.write_bd(1.5);
    w_narrow.write_bd(1.0);
    w_narrow.write_rc(1);
    let out_narrow = expand_custom_entity(
        &wrap_custom(w_narrow.finish(AecClassKind::MultiLeader)),
        &doc,
    );
    let narrow_wf = out_narrow
        .entities
        .iter()
        .find_map(|e| match &e.kind {
            CadEntityKind::Text { width_factor, .. } => Some(*width_factor),
            _ => None,
        })
        .expect("expected narrow text");
    assert!(
        (0.40 - 1e-6..0.90 - 1e-3).contains(&narrow_wf),
        "expected compressed width_factor in [0.40, 0.90), got {narrow_wf}"
    );

    // 3. ml_ver = 5 with sub_ver = 17 (encrypted scalars + permuted (y, x) points) decodes cleanly
    let mut stamp_chars = vec!['a'; 40];
    stamp_chars[4] = '0';
    stamp_chars[16] = '2';
    stamp_chars[30] = '5';
    let stamp: String = stamp_chars.into_iter().collect();
    let mut w5 = BitWriter::new(29, "ANSI_1252");
    w5.write_rc(10); // kernel_ver = 10
    w5.write_rc(17); // header sub_ver = 17
    w5.write_string(&stamp);
    w5.write_string(&encode_cipher_scalar("100.0", 17, &stamp)); // unit_scale
    w5.write_string(&encode_cipher_scalar("0.0", 17, &stamp)); // base_elev
    w5.write_string(&encode_cipher_scalar("0", 17, &stamp)); // assoc_mask
    w5.write_bl(0); // prop_table
    w5.write_string("TDBXDATAMAP_BLOCK_BEGIN_");
    w5.write_string("TDBXDATAMAP_BLOCK_END_");
    w5.write_string("SYMB");
    w5.write_string(&encode_cipher_scalar("0", 17, &stamp)); // ext_flags
                                                             // SymbWithText ver=1 (< 4 -> no cipher)
    w5.write_rc(1);
    w5.push_handle(0x601);
    w5.write_bd(3.5);
    // ml_ver = 5 -> reads sub_ver = 17
    w5.write_rc(5);
    w5.write_rc(17);
    w5.write_string(&encode_cipher_scalar("0", 17, &stamp)); // ml_flags
    w5.write_2rd([2000.0, 4000.0]); // wire (y=2000, x=4000) -> [4000, 2000]
    w5.write_string(&encode_cipher_scalar("-1800.0", 17, &stamp)); // model-space negative shelfLen (abs>=500 -> stays -1800.0)
    w5.write_string(&encode_cipher_scalar("0", 17, &stamp)); // align_or_rot
    w5.write_string("V5-TOP");
    w5.write_string("");
    w5.write_string(&encode_cipher_scalar("1", 17, &stamp)); // n_pts = 1
    w5.write_2rd([1500.0, 3500.0]); // wire (y=1500, x=3500) -> [3500, 1500]
    w5.write_string(&encode_cipher_scalar("1.5", 17, &stamp));
    w5.write_string(&encode_cipher_scalar("1.0", 17, &stamp));
    w5.write_string(&encode_cipher_scalar("1", 17, &stamp));
    let out5 = expand_custom_entity(&wrap_custom(w5.finish(AecClassKind::MultiLeader)), &doc);
    assert!(
        out5.entities.iter().any(|e| matches!(
            &e.kind,
            CadEntityKind::Line { start, end }
                if (start[0] - 4000.0).abs() < 1e-6
                    && (start[1] - 2000.0).abs() < 1e-6
                    && (end[0] - 2200.0).abs() < 1e-6
                    && (end[1] - 2000.0).abs() < 1e-6
        )),
        "ml_ver=5 with sub_ver=17 must un-permute shelf_pt and keep model-space shelfLen=-1800: {:?}",
        out5.entities
    );

    // 4. ml_ver = 5 with sub_ver = 20 (> 19) and n_pts = 33 (> 32) must reject cleanly
    let mut w_bad_sub = BitWriter::new(23, "ANSI_1252");
    w_bad_sub.write_basic_header(100.0);
    w_bad_sub.write_rc(1);
    w_bad_sub.push_handle(0);
    w_bad_sub.write_bd(3.5);
    w_bad_sub.write_rc(5);
    w_bad_sub.write_rc(20); // invalid sub_ver > 19
    let out_bad_sub = expand_custom_entity(
        &wrap_custom(w_bad_sub.finish(AecClassKind::MultiLeader)),
        &doc,
    );
    assert!(out_bad_sub.entities.is_empty());

    let mut w_too_many = BitWriter::new(23, "ANSI_1252");
    w_too_many.write_basic_header(100.0);
    w_too_many.write_rc(1);
    w_too_many.push_handle(0);
    w_too_many.write_bd(3.5);
    w_too_many.write_rc(4);
    w_too_many.write_rc(0);
    w_too_many.write_2rd([0.0, 0.0]);
    w_too_many.write_bd(0.0);
    w_too_many.write_rc(0);
    w_too_many.write_string("A");
    w_too_many.write_string("");
    w_too_many.write_rc(33); // > 32 cap
    for _ in 0..33 {
        w_too_many.write_2rd([10.0, 10.0]);
    }
    let out_too_many = expand_custom_entity(
        &wrap_custom(w_too_many.finish(AecClassKind::MultiLeader)),
        &doc,
    );
    assert!(out_too_many.entities.is_empty());
}

enum TestPropVal<'a> {
    I32(i32),
    F64(f64),
    Str(&'a str),
    Handle(u64),
    Pt3([f64; 3]),
}

fn write_prop_map_entity_header(w: &mut BitWriter, props: &[(&str, TestPropVal<'_>)]) {
    w.write_rc(6); // kernel_ver = 6
    w.write_bd(100.0); // unit_scale
    w.write_bd(0.0); // base_elev
    w.write_rc(0); // assoc_mask
    w.write_bl(0); // prop_table count
    w.write_string("TDBXDATAMAP_BLOCK_BEGIN_");
    for (k, val) in props {
        w.write_string(k);
        match val {
            TestPropVal::I32(v) => {
                w.write_bl(3);
                w.write_bl(*v);
            }
            TestPropVal::F64(v) => {
                w.write_bl(5);
                w.write_bd(*v);
            }
            TestPropVal::Str(s) => {
                w.write_bl(8);
                w.write_string(s);
            }
            TestPropVal::Handle(h) => {
                w.write_bl(0x13);
                w.push_handle(*h);
            }
            TestPropVal::Pt3(p) => {
                w.write_bl(0x4005);
                w.write_3bd(*p);
            }
        }
    }
    w.write_string("TDBXDATAMAP_BLOCK_END_");
}

fn write_empty_pipe_base(w: &mut BitWriter) {
    w.write_bs(1); // interfaces ver=1
    w.push_handle(0);
    w.push_handle(0);
    w.write_bs(2); // pipe_base ver=2
    w.write_bl(0); // n_ports
    w.write_bl(0); // n_links
}

#[test]
fn slice3_cable_tray_default_flags_trough_style_and_connected_end_caps() {
    let doc = CadDocument::new("dwg");

    let build_tray = |extra_props: &[(&str, TestPropVal<'_>)]| -> Vec<CadEntity> {
        let mut props: Vec<(&str, TestPropVal<'_>)> = vec![
            ("Start$point3d", TestPropVal::Pt3([0.0, 0.0, 2800.0])),
            ("End$point3d", TestPropVal::Pt3([2000.0, 0.0, 2800.0])),
            ("B$double", TestPropVal::F64(300.0)),
        ];
        props.extend(extra_props.iter().map(|(k, v)| match v {
            TestPropVal::I32(x) => (*k, TestPropVal::I32(*x)),
            TestPropVal::F64(x) => (*k, TestPropVal::F64(*x)),
            TestPropVal::Str(s) => (*k, TestPropVal::Str(s)),
            TestPropVal::Handle(h) => (*k, TestPropVal::Handle(*h)),
            TestPropVal::Pt3(p) => (*k, TestPropVal::Pt3(*p)),
        }));
        let mut w = BitWriter::new(23, "ANSI_1252");
        write_prop_map_entity_header(&mut w, &props);
        write_empty_pipe_base(&mut w);
        w.write_bs(1);
        expand_custom_entity(&wrap_custom(w.finish(AecClassKind::CableTray)), &doc).entities
    };

    // 1. Default tray (no HasCenLine/ShowCntLine, no SegShow): 2 side rails + 2 end caps = 4 lines (no centerline, no rungs)
    let def_ents = build_tray(&[]);
    assert_eq!(
        def_ents.len(),
        4,
        "default tray without flags must emit only 2 side rails + 2 end caps, got {}",
        def_ents.len()
    );
    assert!(
        !def_ents
            .iter()
            .any(|e| e.common.color == xcad_dwg_sandbox::CadColor::Aci(5)),
        "default tray must not emit ACI 5 centerline"
    );

    // 2. HasCenLine takes precedence over ShowCntLine
    let has_cen_off = build_tray(&[
        ("HasCenLine$int", TestPropVal::I32(0)),
        ("ShowCntLine$int", TestPropVal::I32(1)),
    ]);
    assert!(
        !has_cen_off
            .iter()
            .any(|e| e.common.color == xcad_dwg_sandbox::CadColor::Aci(5)),
        "HasCenLine=0 must override ShowCntLine=1"
    );
    let has_cen_on = build_tray(&[
        ("HasCenLine$int", TestPropVal::I32(1)),
        ("ShowCntLine$int", TestPropVal::I32(0)),
    ]);
    assert!(
        has_cen_on
            .iter()
            .any(|e| e.common.color == xcad_dwg_sandbox::CadColor::Aci(5)),
        "HasCenLine=1 must override ShowCntLine=0"
    );

    // 3. Trough tray (Style=0) emits 0 rungs even when SegShow=1 and SegLen=500
    let trough = build_tray(&[
        ("Style$int", TestPropVal::I32(0)),
        ("SegShow$int", TestPropVal::I32(1)),
        ("SegLen$double", TestPropVal::F64(500.0)),
    ]);
    assert_eq!(
        trough.len(),
        4,
        "trough tray (Style=0) must emit 0 rungs, got {} entities",
        trough.len()
    );

    // 4. Ladder tray (Style=1, SegShow=1, SegLen=500) over 2000 mm emits 3 rungs -> 4 + 3 = 7 entities
    let ladder = build_tray(&[
        ("Style$int", TestPropVal::I32(1)),
        ("SegShow$int", TestPropVal::I32(1)),
        ("SegLen$double", TestPropVal::F64(500.0)),
    ]);
    assert_eq!(ladder.len(), 7, "ladder tray must emit 3 interior rungs");

    // 5. End-cap suppression via IdCNT1 / IdCNT2 (string and handle variants)
    let open_start = build_tray(&[
        ("IdCNT1$string", TestPropVal::Str("1A2B")),
        ("IdCNT2$string", TestPropVal::Str("0")),
    ]);
    assert_eq!(
        open_start.len(),
        3,
        "IdCNT1 connected must suppress start cap only"
    );
    let has_cap_at_x = |ents: &[CadEntity], target_x: f64| {
        ents.iter().any(|e| {
            matches!(
                &e.kind,
                CadEntityKind::Line { start, end }
                    if (start[0] - target_x).abs() < 1e-6
                        && (end[0] - target_x).abs() < 1e-6
                        && (start[1] - end[1]).abs() > 10.0
            )
        })
    };
    assert!(!has_cap_at_x(&open_start, 0.0), "start cap must be omitted");
    assert!(has_cap_at_x(&open_start, 2000.0), "end cap must remain");

    let open_both = build_tray(&[
        ("IdCNT1$handle", TestPropVal::Handle(0x42)),
        ("IdCNT2$string", TestPropVal::Str("3C")),
    ]);
    assert_eq!(
        open_both.len(),
        2,
        "both IdCNT1 and IdCNT2 connected must emit only 2 side rails"
    );
    assert!(!has_cap_at_x(&open_both, 0.0));
    assert!(!has_cap_at_x(&open_both, 2000.0));
}

#[test]
fn slice3_efitting_multiport_rails_open_mouths_and_clean_corners() {
    let doc = CadDocument::new("dwg");
    assert!(AecClassKind::EFitting.is_mep());
    assert_eq!(
        AecClassKind::from_dxf_name(AecClassKind::EFitting.canonical_dxf_name()),
        Some(AecClassKind::EFitting)
    );

    let line_matches = |ents: &[CadEntity], a: [f64; 2], b: [f64; 2]| -> bool {
        let eq = |p: [f64; 3], q: [f64; 2]| (p[0] - q[0]).hypot(p[1] - q[1]) < 1e-3;
        ents.iter().any(|e| match &e.kind {
            CadEntityKind::Line { start, end } => {
                (eq(*start, a) && eq(*end, b)) || (eq(*start, b) && eq(*end, a))
            }
            _ => false,
        })
    };

    // 1. 3-port T-junction: main run along X (width 400 -> h=200), branch along +Y (db3=200 -> h=100)
    let mut w_tee = BitWriter::new(23, "ANSI_1252");
    write_prop_map_entity_header(
        &mut w_tee,
        &[
            ("Mid$point3d", TestPropVal::Pt3([0.0, 0.0, 2800.0])),
            (
                "connectPoint1$point3d",
                TestPropVal::Pt3([1000.0, 0.0, 2800.0]),
            ),
            (
                "connectPoint2$point3d",
                TestPropVal::Pt3([-1000.0, 0.0, 2800.0]),
            ),
            (
                "connectPoint3$point3d",
                TestPropVal::Pt3([0.0, 1000.0, 2800.0]),
            ),
            ("MajBrB$double", TestPropVal::F64(400.0)),
            ("db3$double", TestPropVal::F64(200.0)),
        ],
    );
    let out_tee = expand_custom_entity(&wrap_custom(w_tee.finish(AecClassKind::EFitting)), &doc);
    assert!(!out_tee.used_proxy_fallback);
    assert_eq!(
        out_tee.entities.len(),
        5,
        "3-port T-junction must emit 5 clean rail segments (2 inner corners + 1 straight back rail), got {:?}",
        out_tee.entities
    );
    assert!(line_matches(
        &out_tee.entities,
        [-1000.0, -200.0],
        [1000.0, -200.0]
    ));
    assert!(line_matches(
        &out_tee.entities,
        [1000.0, 200.0],
        [100.0, 200.0]
    ));
    assert!(line_matches(
        &out_tee.entities,
        [100.0, 200.0],
        [100.0, 1000.0]
    ));
    assert!(line_matches(
        &out_tee.entities,
        [-100.0, 1000.0],
        [-100.0, 200.0]
    ));
    assert!(line_matches(
        &out_tee.entities,
        [-100.0, 200.0],
        [-1000.0, 200.0]
    ));
    // Zero end-cap lines across port mouths!
    assert!(!line_matches(
        &out_tee.entities,
        [1000.0, 200.0],
        [1000.0, -200.0]
    ));
    assert!(!line_matches(
        &out_tee.entities,
        [-1000.0, 200.0],
        [-1000.0, -200.0]
    ));
    assert!(!line_matches(
        &out_tee.entities,
        [-100.0, 1000.0],
        [100.0, 1000.0]
    ));

    // 2. 2-port 90-degree elbow (B=300 -> h=150): 4 segments, open mouths
    let mut w_elbow = BitWriter::new(23, "ANSI_1252");
    write_prop_map_entity_header(
        &mut w_elbow,
        &[
            ("Mid$point3d", TestPropVal::Pt3([0.0, 0.0, 2800.0])),
            (
                "connectPoint1$point3d",
                TestPropVal::Pt3([1000.0, 0.0, 2800.0]),
            ),
            (
                "connectPoint2$point3d",
                TestPropVal::Pt3([0.0, 1000.0, 2800.0]),
            ),
            ("B$double", TestPropVal::F64(300.0)),
        ],
    );
    let out_elbow =
        expand_custom_entity(&wrap_custom(w_elbow.finish(AecClassKind::EFitting)), &doc);
    assert_eq!(out_elbow.entities.len(), 4);
    assert!(line_matches(
        &out_elbow.entities,
        [1000.0, 150.0],
        [150.0, 150.0]
    ));
    assert!(line_matches(
        &out_elbow.entities,
        [150.0, 150.0],
        [150.0, 1000.0]
    ));
    assert!(line_matches(
        &out_elbow.entities,
        [-150.0, 1000.0],
        [-150.0, -150.0]
    ));
    assert!(line_matches(
        &out_elbow.entities,
        [-150.0, -150.0],
        [1000.0, -150.0]
    ));

    // 3. 4-port cross (MajBrB=400, MinBrB=200): 8 segments, open mouths
    let mut w_cross = BitWriter::new(23, "ANSI_1252");
    write_prop_map_entity_header(
        &mut w_cross,
        &[
            ("Mid$point3d", TestPropVal::Pt3([0.0, 0.0, 2800.0])),
            (
                "connectPoint1$point3d",
                TestPropVal::Pt3([1000.0, 0.0, 2800.0]),
            ),
            (
                "connectPoint2$point3d",
                TestPropVal::Pt3([-1000.0, 0.0, 2800.0]),
            ),
            (
                "connectPoint3$point3d",
                TestPropVal::Pt3([0.0, 1000.0, 2800.0]),
            ),
            (
                "connectPoint4$point3d",
                TestPropVal::Pt3([0.0, -1000.0, 2800.0]),
            ),
            ("MajBrB$double", TestPropVal::F64(400.0)),
            ("MinBrB$double", TestPropVal::F64(200.0)),
        ],
    );
    let out_cross =
        expand_custom_entity(&wrap_custom(w_cross.finish(AecClassKind::EFitting)), &doc);
    assert_eq!(out_cross.entities.len(), 8);
}

fn write_sheet_cell_attr_v3_sub17(
    w: &mut BitWriter,
    style_id: Option<u64>,
    text_color: Option<u16>,
    align: Option<u8>,
    margin_ratio: Option<f64>,
    text_h: Option<f64>,
) {
    // CellAttr ver=3 (min=3 -> reads sub_ver=17), EMPTY "" stamp!
    w.write_rc(3);
    w.write_rc(17);
    let mut mask: u8 = 0;
    if style_id.is_some() {
        mask |= 0x04;
    }
    if text_color.is_some() {
        mask |= 0x08;
    }
    if align.is_some() {
        mask |= 0x10;
    }
    if margin_ratio.is_some() {
        mask |= 0x20;
    }
    if text_h.is_some() {
        mask |= 0x40;
    }
    w.write_string(&encode_cipher_scalar(&mask.to_string(), 17, ""));
    if let Some(h) = style_id {
        w.push_handle(h);
    }
    if let Some(c) = text_color {
        w.write_string(&encode_cipher_scalar(&c.to_string(), 17, ""));
    }
    if let Some(a) = align {
        w.write_string(&encode_cipher_scalar(&a.to_string(), 17, ""));
    }
    if let Some(mr) = margin_ratio {
        w.write_string(&encode_cipher_scalar(&format!("{mr}"), 17, ""));
    }
    if let Some(th) = text_h {
        w.write_string(&encode_cipher_scalar(&format!("{th}"), 17, ""));
    }
    // ver > 1 => wrap_mode
    w.write_string(&encode_cipher_scalar("0", 17, ""));
}

fn write_sheet_line_style_v2_sub17(w: &mut BitWriter, mode: u8) {
    // LineStyle ver=2 (min=2 -> sub_ver=17), EMPTY "" stamp!
    w.write_rc(2);
    w.write_rc(17);
    w.write_string(&encode_cipher_scalar(&mode.to_string(), 17, ""));
    if mode == 1 {
        w.write_string(&encode_cipher_scalar("3", 17, "")); // color
        w.push_handle(0); // ltype_id
        w.write_string(&encode_cipher_scalar("0.0", 17, "")); // pline_w
    }
}

fn write_sheet_col_v2_sub17(w: &mut BitWriter, width: f64, col_color: Option<u16>) {
    // Col ver=2 (min=2 -> sub_ver=17), EMPTY "" stamp!
    w.write_rc(2);
    w.write_rc(17);
    write_sheet_cell_attr_v3_sub17(w, None, col_color, None, None, None);
    write_sheet_line_style_v2_sub17(w, 0);
    w.write_string(&encode_cipher_scalar("0", 17, "")); // col_flags
    w.write_string(&encode_cipher_scalar(&format!("{width}"), 17, "")); // col_width
}

fn write_sheet_row_v2_sub17(w: &mut BitWriter, row_type: u8, row_h: f64) {
    // Row ver=2: ORDER CRITICAL -> FIRST LineStyle, THEN sub_ver=17 with EMPTY "" stamp!
    w.write_rc(2);
    write_sheet_line_style_v2_sub17(w, 0);
    w.write_rc(17);
    w.write_string(&encode_cipher_scalar(&row_type.to_string(), 17, ""));
    w.write_string(&encode_cipher_scalar(&format!("{row_h}"), 17, ""));
    w.write_string(&encode_cipher_scalar("0", 17, "")); // extra
}

fn write_sheet_cell_v3_sub17(
    w: &mut BitWriter,
    is_top_grid: bool,
    merge_idx_1based: u16,
    text: &str,
    block_handle: u64,
    text_color: Option<u16>,
) {
    // Cell ver=3 (min=3 -> sub_ver=17), EMPTY "" stamp!
    w.write_rc(3);
    w.write_rc(17);
    w.write_string(&encode_cipher_scalar(&merge_idx_1based.to_string(), 17, ""));
    if !(is_top_grid && merge_idx_1based != 0) {
        write_sheet_cell_attr_v3_sub17(w, None, text_color, None, None, None);
        w.write_string(text);
    }
    // ver > 1 ALWAYS pushes handle regardless of merge_idx_1based
    w.push_handle(block_handle);
}

#[test]
fn slice4_sheet_cipher_scoping_upward_rows_merged_grid_and_symbol_blocks() {
    assert_eq!(
        AecClassKind::from_dxf_name(AecClassKind::Sheet.canonical_dxf_name()),
        Some(AecClassKind::Sheet)
    );
    assert!(!AecClassKind::Sheet.is_mep());

    let mut doc = CadDocument::new("dwg");
    doc.blocks.insert(
        "DoorSym".to_string(),
        xcad_dwg_sandbox::CadBlock {
            name: "DoorSym".to_string(),
            base_pt: [0.0, 0.0, 0.0],
            entities: vec![
                CadEntity {
                    common: CadEntityCommon::default(),
                    kind: CadEntityKind::Line {
                        start: [0.0, 0.0, 0.0],
                        end: [100.0, 0.0, 0.0],
                    },
                },
                CadEntity {
                    common: CadEntityCommon::default(),
                    kind: CadEntityKind::Line {
                        start: [0.0, 0.0, 0.0],
                        end: [0.0, 50.0, 0.0],
                    },
                },
                CadEntity {
                    common: CadEntityCommon::default(),
                    kind: CadEntityKind::Text {
                        ins_pt: [50.0, 25.0, 0.0],
                        align_pt: [50.0, 25.0],
                        height: 10.0,
                        rotation_rad: 0.0,
                        width_factor: 0.7,
                        oblique_rad: 0.0,
                        horiz_align: 1,
                        vert_align: 2,
                        style: "Standard".to_string(),
                        raw_text: "$TEXT$".to_string(),
                    },
                },
            ],
        },
    );
    doc.block_handle_names.insert(0x801, "DoorSym".to_string());

    // Non-zero 40-char stamp with digits [4]='0', [16]='4', [30]='2' -> k = 42
    let mut stamp_chars = vec!['a'; 40];
    stamp_chars[4] = '0';
    stamp_chars[16] = '4';
    stamp_chars[30] = '2';
    let stamp: String = stamp_chars.into_iter().collect();

    let mut w = BitWriter::new(29, "ANSI_1252");
    // (1) AecEntityHeader kernel_ver=10, sub_ver=17, stamp with k=42, unitScale=100
    w.write_rc(10);
    w.write_rc(17);
    w.write_string(&stamp);
    w.write_string(&encode_cipher_scalar("100.0", 17, &stamp)); // unit_scale
    w.write_string(&encode_cipher_scalar("0.0", 17, &stamp)); // base_elev
    w.write_string(&encode_cipher_scalar("0", 17, &stamp)); // assoc_mask
    w.write_bl(0); // prop_table
    w.write_string("TDBXDATAMAP_BLOCK_BEGIN_");
    w.write_string("TDBXDATAMAP_BLOCK_END_");
    w.write_string("SHEET");
    w.write_string(&encode_cipher_scalar("0", 17, &stamp)); // ext_flags

    // (2) sheet_ver = 5
    w.write_rc(5);
    // (3) default_cell_attr (empty stamp)
    write_sheet_cell_attr_v3_sub17(&mut w, None, Some(7), Some(5), Some(0.15), Some(3.5));
    // (4) outer_border_style
    write_sheet_line_style_v2_sub17(&mut w, 0);
    // (5) inner_horiz_style
    write_sheet_line_style_v2_sub17(&mut w, 0);
    // (6) inner_vert_style (sheet_ver > 1)
    write_sheet_line_style_v2_sub17(&mut w, 0);
    // (7) TitleHeader: row + cell(false) + ver=2 + sub_ver=17("" stamp) + show_title=1
    write_sheet_row_v2_sub17(&mut w, 0, 10.0);
    write_sheet_cell_v3_sub17(&mut w, false, 0, "DOOR SCHEDULE", 0, None);
    w.write_rc(2); // title_ver
    w.write_rc(17); // title sub_ver (empty stamp!)
    w.write_string(&encode_cipher_scalar("1", 17, "")); // show_title = 1

    // (8) top_cur: sheet_ver=5 >= 5 -> reads sub_ver=17 keyed with &header.stamp!
    w.write_rc(17);
    // (9) n_cols = 2 (u16 because sheet_ver > 2)
    w.write_string(&encode_cipher_scalar("2", 17, &stamp));
    // (10) 2x Col: W0=20 (2000mm), W1=30 (3000mm), col0 inherits color ACI 2
    write_sheet_col_v2_sub17(&mut w, 20.0, Some(2));
    write_sheet_col_v2_sub17(&mut w, 30.0, None);
    // (11) n_rows = 3
    w.write_string(&encode_cipher_scalar("3", 17, &stamp));
    // (12) 3x Row: r=0 (bottom) auto row_type=4 -> default_row_h=8 (800mm), r=1 H=8 (800mm), r=2 (top) H=10 (1000mm)
    write_sheet_row_v2_sub17(&mut w, 4, 99.0); // row_type=4 & auto_mode=0 -> uses default_row_h (8.0)
    write_sheet_row_v2_sub17(&mut w, 0, 8.0);
    write_sheet_row_v2_sub17(&mut w, 0, 10.0);
    // (13) n_merged = 1
    w.write_string(&encode_cipher_scalar("1", 17, &stamp));
    // (14) Merge #1: top row r=2 spans cols c=0..=1
    write_sheet_cell_v3_sub17(&mut w, false, 0, "HEADER-TOP", 0, Some(1));
    w.write_rc(3); // merge ver=3 (>=2 -> i16, min=3 -> sub_ver=17 empty stamp)
    w.write_rc(17);
    w.write_string(&encode_cipher_scalar("2", 17, "")); // r0
    w.write_string(&encode_cipher_scalar("0", 17, "")); // c0
    w.write_string(&encode_cipher_scalar("2", 17, "")); // r1
    w.write_string(&encode_cipher_scalar("1", 17, "")); // c1

    // (15) 3 * 2 = 6 top-grid cells (row-major: r=0 c=0, r=0 c=1, r=1 c=0, r=1 c=1, r=2 c=0, r=2 c=1)
    // r=0, c=0: bottom-left cell inheriting col0 color ACI 2
    write_sheet_cell_v3_sub17(&mut w, true, 0, "ROW0-BOT", 0, None);
    // r=0, c=1: embedded symbol block ^B{...} with handle 0x801 and $TEXT$=M1021
    write_sheet_cell_v3_sub17(
        &mut w,
        true,
        0,
        "^B{BLOCK=DoorSym;FLAG=0}{$TEXT$=M1021}",
        0x801,
        None,
    );
    // r=1, c=0: long text that must shrink width_factor into [0.35, 1.0)
    write_sheet_cell_v3_sub17(
        &mut w,
        true,
        0,
        "VERY-LONG-SCHEDULE-DESCRIPTION-TEXT-123456",
        0,
        None,
    );
    // r=1, c=1: simple text
    write_sheet_cell_v3_sub17(&mut w, true, 0, "MID-RIGHT", 0, None);
    // r=2, c=0 & r=2, c=1: merged into Merge #1 (merge_idx_1based = 1) -> SKIP CellAttr & text, STILL pop handle!
    write_sheet_cell_v3_sub17(&mut w, true, 1, "", 0, None);
    write_sheet_cell_v3_sub17(&mut w, true, 1, "", 0, None);

    // (16) default_row_h = 8.0
    w.write_string(&encode_cipher_scalar("8.0", 17, &stamp));
    // (17) corner_mode = 1 (TopLeft)
    w.write_string(&encode_cipher_scalar("1", 17, &stamp));
    // (18) ins_pt = [1000, 5000, 0] -> wire permuted (y=5000, z=0, x=1000) because top_cur.sub_ver == 17!
    w.write_3bd([5000.0, 0.0, 1000.0]);
    // (19) rot_rad = 0.0
    w.write_string(&encode_cipher_scalar("0.0", 17, &stamp));
    // (20) table_auto_mode = 0 (sheet_ver >= 4)
    w.write_string(&encode_cipher_scalar("0", 17, &stamp));

    doc.layouts.push(CadLayout {
        name: "Model".to_string(),
        block_name: "*Model_Space".to_string(),
        is_paper: false,
        tab_order: 0,
        entities: vec![wrap_custom(w.finish(AecClassKind::Sheet))],
    });

    expand_document_custom_entities(&mut doc);
    let ents = &doc.layouts[0].entities;
    assert!(
        !ents.is_empty(),
        "Sheet v5 with mixed stamp/empty-stamp cipher scopes must decode natively"
    );

    // 1. NEVER emit raw ^B{...} text
    assert!(
        !ents.iter().any(|e| matches!(
            &e.kind,
            CadEntityKind::Text { raw_text, .. } if raw_text.contains("^B{")
        )),
        "raw ^B{{...}} directive must never be emitted as visible text"
    );

    // 2. Upward row stacking: P_TL=(1000,5000), H_grid=800+800+1000=2600 -> P_BL=(1000,2400)
    //    HEADER-TOP (r=2) must sit ABOVE MID-RIGHT (r=1) which sits ABOVE ROW0-BOT (r=0)!
    let find_text = |needle: &str| {
        ents.iter()
            .find_map(|e| match &e.kind {
                CadEntityKind::Text {
                    ins_pt,
                    width_factor,
                    raw_text,
                    ..
                } if raw_text == needle => Some((*ins_pt, *width_factor, e.common.color)),
                _ => None,
            })
            .unwrap_or_else(|| panic!("expected text {needle:?} in {ents:?}"))
    };
    let (title_pt, _, _) = find_text("DOOR SCHEDULE");
    let (hdr_pt, _, hdr_col) = find_text("HEADER-TOP");
    let (mid_pt, _, _) = find_text("MID-RIGHT");
    let (bot_pt, _, bot_col) = find_text("ROW0-BOT");
    let (_, long_wf, _) = find_text("VERY-LONG-SCHEDULE-DESCRIPTION-TEXT-123456");
    let (sym_pt, _, _) = find_text("M1021");

    assert!(
        title_pt[1] > 5000.0,
        "title must sit above top border y=5000, got {}",
        title_pt[1]
    );
    assert!(
        hdr_pt[1] > 4000.0 && hdr_pt[1] < 5000.0,
        "top row r=2 must sit in [4000, 5000], got {}",
        hdr_pt[1]
    );
    assert!(
        mid_pt[1] > 3200.0 && mid_pt[1] < 4000.0,
        "middle row r=1 must sit in [3200, 4000], got {}",
        mid_pt[1]
    );
    assert!(
        bot_pt[1] > 2400.0 && bot_pt[1] < 3200.0,
        "bottom row r=0 must sit in [2400, 3200], got {}",
        bot_pt[1]
    );

    // 3. 3-tier color inheritance: Cell override ACI 1 on HEADER-TOP, Col0 ACI 2 on ROW0-BOT
    assert_eq!(hdr_col, xcad_dwg_sandbox::CadColor::Aci(1));
    assert_eq!(bot_col, xcad_dwg_sandbox::CadColor::Aci(2));

    // 4. Long cell text compresses width_factor into [0.35, 0.70)
    assert!(
        (0.35 - 1e-6..0.69).contains(&long_wf),
        "long cell text must shrink width_factor into [0.35, 0.69), got {long_wf}"
    );

    // 5. Internal vertical grid line at x=3000 must break across merged top row [4000, 5000]!
    let vert_lines_at_3000: Vec<(f64, f64)> = ents
        .iter()
        .filter_map(|e| match &e.kind {
            CadEntityKind::Line { start, end }
                if (start[0] - 3000.0).abs() < 1e-3 && (end[0] - 3000.0).abs() < 1e-3 =>
            {
                Some((start[1].min(end[1]), start[1].max(end[1])))
            }
            _ => None,
        })
        .collect();
    assert!(
        !vert_lines_at_3000.is_empty(),
        "expected internal vertical grid line at x=3000"
    );
    for (y0, y1) in &vert_lines_at_3000 {
        assert!(
            *y1 <= 4000.0 + 1e-3,
            "internal vertical line at x=3000 must not enter merged top row (y>4000), got ({y0}, {y1})"
        );
    }

    // 6. Symbol block DoorSym geometry + override text M1021 positioned inside cell (r=0, c=1): x in [3000, 6000], y in [2400, 3200]
    assert!(
        sym_pt[0] > 3000.0 && sym_pt[0] < 6000.0 && sym_pt[1] > 2400.0 && sym_pt[1] < 3200.0,
        "override text M1021 must be centered inside cell (0,1), got {sym_pt:?}"
    );
    let sym_lines_in_cell = ents
        .iter()
        .filter(|e| match &e.kind {
            CadEntityKind::Line { start, end } => {
                start[0] > 3001.0
                    && end[0] < 5999.0
                    && start[1] > 2401.0
                    && end[1] < 3199.0
                    && start[1] < 3199.0
                    && end[1] > 2401.0
            }
            _ => false,
        })
        .count();
    assert!(
        sym_lines_in_cell >= 2,
        "expected >= 2 transformed DoorSym block lines inside cell (0,1), got {sym_lines_in_cell}"
    );
}

#[test]
fn slice5_drawing_name_and_arrow_decoders_bounds_and_empty_guard() {
    assert_eq!(
        AecClassKind::from_dxf_name(AecClassKind::DrawingName.canonical_dxf_name()),
        Some(AecClassKind::DrawingName)
    );
    assert_eq!(
        AecClassKind::from_dxf_name(AecClassKind::Arrow.canonical_dxf_name()),
        Some(AecClassKind::Arrow)
    );
    assert!(!AecClassKind::DrawingName.is_mep());
    assert!(!AecClassKind::Arrow.is_mep());

    let mut doc = CadDocument::new("dwg");
    doc.style_handle_names
        .insert(0x901, "TitleStyle".to_string());

    // 1. DrawingName ver=2 with insert_pt2 overrides legacy_pt, emits title + double underline + scale text
    let mut w_dn = BitWriter::new(23, "ANSI_1252");
    w_dn.write_basic_header(100.0);
    w_dn.write_bs(2); // dn_ver = 2 (< 4 -> sub_ver = 0)
    w_dn.write_3bd([10.0, 20.0, 0.0]); // legacy_pt (ignored because dn_ver > 1 and insert_pt2 is valid)
    w_dn.write_string("GROUND FLOOR PLAN");
    w_dn.write_string("1:100");
    w_dn.write_bd(0.0); // rot_rad
    w_dn.write_bd(5.0); // title_h (paper -> 500mm)
    w_dn.write_bd(3.5); // scale_h (paper -> 350mm)
    w_dn.write_bd(0.8); // title_wf
    w_dn.write_bd(0.7); // scale_wf
    w_dn.push_handle(0x901); // title_style_id
    w_dn.push_handle(0x901); // scale_style_id
    w_dn.write_bit(1); // show_scale = true
    w_dn.write_bs(1); // align_flags = 1 (Center)
    w_dn.write_bs(7); // color_idx
    w_dn.write_3bd([5000.0, 2000.0, 0.0]); // insert_pt2
    let out_dn = expand_custom_entity(&wrap_custom(w_dn.finish(AecClassKind::DrawingName)), &doc);
    assert!(!out_dn.used_proxy_fallback);
    let dn_texts: Vec<(&str, [f64; 3], u16)> = out_dn
        .entities
        .iter()
        .filter_map(|e| match &e.kind {
            CadEntityKind::Text {
                raw_text,
                ins_pt,
                horiz_align,
                ..
            } => Some((raw_text.as_str(), *ins_pt, *horiz_align)),
            _ => None,
        })
        .collect();
    assert_eq!(
        dn_texts.len(),
        2,
        "expected title + scale text: {dn_texts:?}"
    );
    assert_eq!(dn_texts[0].0, "GROUND FLOOR PLAN");
    assert!((dn_texts[0].1[0] - 5000.0).abs() < 1e-3);
    assert!(
        dn_texts[0].1[1] > 2000.0,
        "title must sit above underline y=2000"
    );
    assert_eq!(dn_texts[0].2, 1, "center align");
    assert_eq!(dn_texts[1].0, "1:100");
    assert!(
        dn_texts[1].1[1] < 2000.0,
        "scale text must sit below underline y=2000"
    );

    let underline_count = out_dn
        .entities
        .iter()
        .filter(|e| {
            matches!(
                e.kind,
                CadEntityKind::Line { .. } | CadEntityKind::LwPolyline { .. }
            )
        })
        .count();
    assert_eq!(underline_count, 2, "expected double underline (2 segments)");

    // 2. DrawingName with corrupt > MAX_AEC_COORD point rejects cleanly (triggers proxy fallback when proxy present)
    let mut w_dn_bad = BitWriter::new(23, "ANSI_1252");
    w_dn_bad.write_basic_header(100.0);
    w_dn_bad.write_bs(1); // dn_ver = 1
    w_dn_bad.write_3bd([1.0e15, 0.0, 0.0]); // > MAX_AEC_COORD
    w_dn_bad.write_string("BAD");
    w_dn_bad.write_string("");
    for _ in 0..5 {
        w_dn_bad.write_bd(0.0);
    }
    w_dn_bad.push_handle(0);
    w_dn_bad.push_handle(0);
    w_dn_bad.write_bit(0);
    w_dn_bad.write_bs(0);
    w_dn_bad.write_bs(7);
    let out_dn_bad = expand_custom_entity(
        &wrap_custom(w_dn_bad.finish(AecClassKind::DrawingName)),
        &doc,
    );
    assert!(
        out_dn_bad.entities.is_empty(),
        "DrawingName with coordinate > MAX_AEC_COORD must fail validation"
    );

    // 3. Arrow ver=4 with 2-vertex shaft, arrow_size=3.0 (300mm -> half_w = 40mm), top & bottom labels
    let mut w_ar = BitWriter::new(23, "ANSI_1252");
    w_ar.write_basic_header(100.0);
    w_ar.write_rc(1); // SymbWithText ver=1
    w_ar.push_handle(0x901);
    w_ar.write_bd(3.0);
    w_ar.write_rc(4); // ar_ver = 4 (< 6 -> sub_ver = 0)
    w_ar.write_rc(1); // style_code
    w_ar.write_string("UP");
    w_ar.write_3bd([500.0, 150.0, 0.0]); // text_pos
    w_ar.write_curve_loop_2d(false, &[([0.0, 0.0], 0.0), ([1000.0, 0.0], 0.0)]);
    w_ar.write_bd(3.0); // arrow_size (paper -> 300mm)
    w_ar.write_rc(0); // sub_style
    w_ar.write_bd(0.02); // slope
    w_ar.write_bit(1); // has_bottom = true
    w_ar.write_string("i=2%");
    w_ar.write_3bd([500.0, -150.0, 0.0]); // bottom_pos
    let out_ar = expand_custom_entity(&wrap_custom(w_ar.finish(AecClassKind::Arrow)), &doc);
    assert!(!out_ar.used_proxy_fallback);
    assert!(
        out_ar.entities.iter().any(|e| matches!(
            &e.kind,
            CadEntityKind::LwPolyline { vertices, .. } if vertices.len() == 2
        )),
        "expected Arrow shaft LwPolyline"
    );
    let head = out_ar
        .entities
        .iter()
        .find_map(|e| match &e.kind {
            CadEntityKind::Solid { corners, .. } => Some(*corners),
            _ => None,
        })
        .expect("expected filled Solid arrowhead");
    // Tip at (1000, 0), base at x = 1000 - 300 = 700, half_w = (2/15)*300 = 40 -> y = ±40
    assert!((head[0][0] - 1000.0).abs() < 1e-6 && head[0][1].abs() < 1e-6);
    assert!((head[1][0] - 700.0).abs() < 1e-6 && (head[1][1] - 40.0).abs() < 1e-6);
    assert!((head[2][0] - 700.0).abs() < 1e-6 && (head[2][1] + 40.0).abs() < 1e-6);
    let ar_texts: Vec<&str> = out_ar
        .entities
        .iter()
        .filter_map(|e| match &e.kind {
            CadEntityKind::Text { raw_text, .. } => Some(raw_text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(ar_texts, vec!["UP", "i=2%"]);

    // 4. Arrow with n_verts < 2 MUST return empty (never fabricate geometry at (0,0)!)
    let mut w_ar_empty = BitWriter::new(23, "ANSI_1252");
    w_ar_empty.write_basic_header(100.0);
    w_ar_empty.write_rc(1);
    w_ar_empty.push_handle(0);
    w_ar_empty.write_bd(3.0);
    w_ar_empty.write_rc(2); // ar_ver = 2
    w_ar_empty.write_rc(1);
    w_ar_empty.write_string("EMPTY");
    w_ar_empty.write_3bd([0.0, 0.0, 0.0]);
    w_ar_empty.write_curve_loop_2d(false, &[([0.0, 0.0], 0.0)]); // n_verts = 1 < 2
    w_ar_empty.write_bd(3.0);
    let out_ar_empty =
        expand_custom_entity(&wrap_custom(w_ar_empty.finish(AecClassKind::Arrow)), &doc);
    assert!(
        out_ar_empty.entities.is_empty(),
        "Arrow with n_verts < 2 must emit 0 entities (never fabricate at origin)"
    );
}

#[test]
fn slice4_r2_sheet_expansion_cap_blocks_dos_oom() {
    use xcad_dwg_sandbox::ir::CadBlock;

    let mut doc = CadDocument::new("dwg");
    // Dense 100-line symbol block referenced by 256 x 10 = 2,560 cells -> 256,000 > 200,000 cap.
    let dense_entities: Vec<CadEntity> = (0..100)
        .map(|i| CadEntity {
            common: CadEntityCommon::default(),
            kind: CadEntityKind::Line {
                start: [0.0, i as f64, 0.0],
                end: [10.0, i as f64, 0.0],
            },
        })
        .collect();
    doc.blocks.insert(
        "DenseSym".to_string(),
        CadBlock {
            name: "DenseSym".to_string(),
            base_pt: [0.0, 0.0, 0.0],
            entities: dense_entities,
        },
    );

    let n_cols: u16 = 256;
    let n_rows: u16 = 10;
    let mut w = BitWriter::new(23, "ANSI_1252");
    w.write_basic_header(1.0);
    w.write_rc(4); // sheet_ver = 4 (< 5 -> sub_ver = 0)
                   // default CellAttr (ver=1, mask=0)
    w.write_rc(1);
    w.write_rc(0);
    // outer, inner_h, inner_v LineStyle (ver=1, mode=2 hidden to isolate cell block count)
    for _ in 0..3 {
        w.write_rc(1);
        w.write_rc(2);
    }
    // TitleHeader: Row (ver=1, LineStyle(ver=1,mode=2), type=0, h=10, extra=0), Cell (ver=1, merge=0, attr, ""), ver=1, show=0
    w.write_rc(1);
    w.write_rc(1);
    w.write_rc(2);
    w.write_rc(0);
    w.write_bd(10.0);
    w.write_rc(0);
    w.write_rc(1);
    w.write_bs(0);
    w.write_rc(1);
    w.write_rc(0);
    w.write_string("");
    w.write_rc(1);
    w.write_rc(0);
    // n_cols = 256
    w.write_bs(n_cols);
    for _ in 0..n_cols {
        w.write_rc(1); // col ver
        w.write_rc(1); // attr ver
        w.write_rc(0); // mask
        w.write_rc(1); // line style ver
        w.write_rc(2); // hidden
        w.write_rc(0); // flags
        w.write_bd(100.0); // width
    }
    // n_rows = 10
    w.write_bs(n_rows);
    for _ in 0..n_rows {
        w.write_rc(1); // row ver
        w.write_rc(1); // line style ver
        w.write_rc(2); // hidden
        w.write_rc(0); // row_type
        w.write_bd(100.0); // row_h
        w.write_rc(0); // extra
    }
    // n_merged = 0
    w.write_bs(0);
    // 256 * 10 cells referencing DenseSym
    for _ in 0..(usize::from(n_cols) * usize::from(n_rows)) {
        w.write_rc(1); // cell ver = 1
        w.write_bs(0); // merge_idx = 0
        w.write_rc(1); // attr ver
        w.write_rc(0); // mask
        w.write_string("^B{BLOCK=DenseSym;FLAG=0}");
    }
    w.write_bd(100.0); // default_row_h
    w.write_rc(7); // BottomLeft
    w.write_3bd([0.0, 0.0, 0.0]);
    w.write_bd(0.0); // rot_rad
    w.write_rc(0); // table_auto_mode

    let ent = wrap_custom(w.finish(AecClassKind::Sheet));
    let out = expand_custom_entity(&ent, &doc);
    assert!(
        out.entities.len() <= 200_000 && out.entities.is_empty(),
        "dense schedule table exceeding 200,000 expanded entities must be capped/rejected cleanly, got {}",
        out.entities.len()
    );
}

#[test]
fn slice4_r2_sheet_text_only_block_bbox_align_pt_hatch_deflines_and_nested_entities() {
    use std::f64::consts::FRAC_PI_2;
    use xcad_dwg_sandbox::ir::{CadBlock, CadHatchDefLine, CadHatchLoop, CadPolylineVertex};

    let mut doc = CadDocument::new("dwg");

    // 1. Text-only block with explicit right-aligned align_pt != ins_pt
    doc.blocks.insert(
        "TextOnlySym".to_string(),
        CadBlock {
            name: "TextOnlySym".to_string(),
            base_pt: [0.0, 0.0, 0.0],
            entities: vec![CadEntity {
                common: CadEntityCommon::default(),
                kind: CadEntityKind::Text {
                    ins_pt: [0.0, 0.0, 0.0],
                    align_pt: [40.0, 0.0],
                    height: 10.0,
                    rotation_rad: 0.0,
                    width_factor: 0.8,
                    oblique_rad: 0.0,
                    horiz_align: 2, // Right
                    vert_align: 0,
                    style: "Standard".to_string(),
                    raw_text: "SYM-01".to_string(),
                },
            }],
        },
    );

    // 2. Child block referenced by nested Insert (+ self-recursive cycle guard)
    doc.blocks.insert(
        "InnerMark".to_string(),
        CadBlock {
            name: "InnerMark".to_string(),
            base_pt: [0.0, 0.0, 0.0],
            entities: vec![
                CadEntity {
                    common: CadEntityCommon::default(),
                    kind: CadEntityKind::Line {
                        start: [0.0, 0.0, 0.0],
                        end: [20.0, 20.0, 0.0],
                    },
                },
                // Cyclic self-insert must terminate safely at bounded depth
                CadEntity {
                    common: CadEntityCommon::default(),
                    kind: CadEntityKind::Insert {
                        block_name: "InnerMark".to_string(),
                        ins_pt: [0.0, 0.0, 0.0],
                        scale: [1.0, 1.0, 1.0],
                        rotation_rad: 0.0,
                        num_cols: 1,
                        num_rows: 1,
                        col_spacing: 0.0,
                        row_spacing: 0.0,
                        attribs: Vec::new(),
                    },
                },
            ],
        },
    );

    // 3. Rich block containing Hatch (with def_lines), Ellipse, Spline, MText, and nested Insert
    doc.blocks.insert(
        "RichSym".to_string(),
        CadBlock {
            name: "RichSym".to_string(),
            base_pt: [0.0, 0.0, 0.0],
            entities: vec![
                CadEntity {
                    common: CadEntityCommon::default(),
                    kind: CadEntityKind::Hatch {
                        is_solid: false,
                        hatch_style: 0,
                        elevation: 0.0,
                        pattern_name: "ANSI31".to_string(),
                        loops: vec![CadHatchLoop {
                            closed: true,
                            vertices: vec![
                                CadPolylineVertex {
                                    x: 0.0,
                                    y: 0.0,
                                    bulge: 0.0,
                                },
                                CadPolylineVertex {
                                    x: 100.0,
                                    y: 0.0,
                                    bulge: 0.0,
                                },
                                CadPolylineVertex {
                                    x: 100.0,
                                    y: 100.0,
                                    bulge: 0.0,
                                },
                                CadPolylineVertex {
                                    x: 0.0,
                                    y: 100.0,
                                    bulge: 0.0,
                                },
                            ],
                        }],
                        def_lines: vec![CadHatchDefLine {
                            angle_rad: 0.0,
                            base_pt: [10.0, 20.0],
                            offset: [0.0, 10.0],
                            dashes: vec![5.0, -5.0],
                        }],
                    },
                },
                CadEntity {
                    common: CadEntityCommon::default(),
                    kind: CadEntityKind::Ellipse {
                        center: [50.0, 50.0, 0.0],
                        major_axis: [30.0, 0.0, 0.0],
                        axis_ratio: 0.5,
                        start_param: 0.0,
                        end_param: std::f64::consts::TAU,
                    },
                },
                CadEntity {
                    common: CadEntityCommon::default(),
                    kind: CadEntityKind::Spline {
                        degree: 2,
                        closed: false,
                        knots: vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0],
                        control_points: vec![
                            [0.0, 0.0, 0.0, 1.0],
                            [50.0, 100.0, 0.0, 1.0],
                            [100.0, 0.0, 0.0, 1.0],
                        ],
                        fit_points: vec![[0.0, 0.0, 0.0], [100.0, 0.0, 0.0]],
                    },
                },
                CadEntity {
                    common: CadEntityCommon::default(),
                    kind: CadEntityKind::MText {
                        ins_pt: [50.0, 50.0, 0.0],
                        x_axis_dir: [1.0, 0.0, 0.0],
                        height: 10.0,
                        rect_width: 80.0,
                        attachment: 5,
                        style: "Standard".to_string(),
                        raw_text: "$TAG$".to_string(),
                    },
                },
                CadEntity {
                    common: CadEntityCommon::default(),
                    kind: CadEntityKind::Insert {
                        block_name: "InnerMark".to_string(),
                        ins_pt: [10.0, 10.0, 0.0],
                        scale: [1.0, 1.0, 1.0],
                        rotation_rad: 0.0,
                        num_cols: 1,
                        num_rows: 1,
                        col_spacing: 0.0,
                        row_spacing: 0.0,
                        attribs: Vec::new(),
                    },
                },
            ],
        },
    );

    // 1 row x 2 cols table rotated by +90 deg (FRAC_PI_2), cell size 500 x 500
    let mut w = BitWriter::new(23, "ANSI_1252");
    w.write_basic_header(1.0);
    w.write_rc(4); // sheet_ver = 4
    w.write_rc(1); // default CellAttr ver=1
    w.write_rc(0);
    for _ in 0..3 {
        w.write_rc(1);
        w.write_rc(2); // hidden grid lines so we inspect pure symbol block output
    }
    // TitleHeader (hidden)
    w.write_rc(1);
    w.write_rc(1);
    w.write_rc(2);
    w.write_rc(0);
    w.write_bd(100.0);
    w.write_rc(0);
    w.write_rc(1);
    w.write_bs(0);
    w.write_rc(1);
    w.write_rc(0);
    w.write_string("");
    w.write_rc(1);
    w.write_rc(0);
    // 2 columns x 500mm
    w.write_bs(2);
    for _ in 0..2 {
        w.write_rc(1);
        w.write_rc(1);
        w.write_rc(0);
        w.write_rc(1);
        w.write_rc(2);
        w.write_rc(0);
        w.write_bd(500.0);
    }
    // 1 row x 500mm
    w.write_bs(1);
    w.write_rc(1);
    w.write_rc(1);
    w.write_rc(2);
    w.write_rc(0);
    w.write_bd(500.0);
    w.write_rc(0);
    // 0 merges
    w.write_bs(0);
    // Cell (0,0): TextOnlySym
    w.write_rc(1);
    w.write_bs(0);
    w.write_rc(1);
    w.write_rc(0);
    w.write_string("^B{BLOCK=TextOnlySym;FLAG=0}");
    // Cell (0,1): RichSym with $TAG$ override
    w.write_rc(1);
    w.write_bs(0);
    w.write_rc(1);
    w.write_rc(0);
    w.write_string("^B{BLOCK=RichSym;FLAG=0}{$TAG$=M-101}");
    w.write_bd(500.0);
    w.write_rc(7); // BottomLeft
    w.write_3bd([1000.0, 2000.0, 0.0]);
    w.write_bd(FRAC_PI_2); // +90 deg table rotation
    w.write_rc(0);

    let out = expand_custom_entity(&wrap_custom(w.finish(AecClassKind::Sheet)), &doc);
    assert!(
        !out.used_proxy_fallback && !out.entities.is_empty(),
        "text-only + rich symbol blocks must decode without bbox scale overflow"
    );

    // Verify TextOnlySym: reasonable height (no 1e7 overflow) AND independent align_pt mapping
    let sym_text = out
        .entities
        .iter()
        .find_map(|e| match &e.kind {
            CadEntityKind::Text {
                ins_pt,
                align_pt,
                height,
                raw_text,
                ..
            } if raw_text == "SYM-01" => Some((*ins_pt, *align_pt, *height)),
            _ => None,
        })
        .expect("expected SYM-01 text from TextOnlySym block");
    assert!(
        sym_text.2 > 10.0 && sym_text.2 < 500.0,
        "text-only block height must fit inside 500mm cell without 1e7 overflow, got {}",
        sym_text.2
    );
    let align_sep = (sym_text.1[0] - sym_text.0[0]).hypot(sym_text.1[1] - sym_text.0[1]);
    assert!(
        align_sep > 50.0,
        "Text.align_pt must be mapped independently of ins_pt (sep={align_sep})"
    );

    // Verify Hatch.def_lines transformed (uniform_scale = 420 / 100 = 4.2, rot = +FRAC_PI_2)
    let def_line = out
        .entities
        .iter()
        .find_map(|e| match &e.kind {
            CadEntityKind::Hatch { def_lines, .. } if !def_lines.is_empty() => {
                Some(def_lines[0].clone())
            }
            _ => None,
        })
        .expect("expected transformed Hatch with def_lines from RichSym");
    assert!(
        (def_line.angle_rad - FRAC_PI_2).abs() < 1e-6,
        "Hatch def_line.angle_rad must rotate by +FRAC_PI_2, got {}",
        def_line.angle_rad
    );
    // Original offset [0, 10] rotated +90 deg & scaled by 4.2 -> [-42.0, 0.0]
    assert!(
        (def_line.offset[0] + 42.0).abs() < 1e-3 && def_line.offset[1].abs() < 1e-3,
        "Hatch def_line.offset must scale & rotate, got {:?}",
        def_line.offset
    );
    assert!(
        (def_line.dashes[0] - 21.0).abs() < 1e-3 && (def_line.dashes[1] + 21.0).abs() < 1e-3,
        "Hatch def_line.dashes must scale by 4.2, got {:?}",
        def_line.dashes
    );
    assert!(
        def_line.base_pt[0] > 500.0 && def_line.base_pt[0] < 1000.0 && def_line.base_pt[1] > 2500.0,
        "Hatch def_line.base_pt must map into rotated cell (0,1), got {:?}",
        def_line.base_pt
    );

    // Verify Ellipse emitted and rotated (+90 deg turns [30, 0] into [0, +126])
    let ellipse_maj = out
        .entities
        .iter()
        .find_map(|e| match &e.kind {
            CadEntityKind::Ellipse { major_axis, .. } => Some(*major_axis),
            _ => None,
        })
        .expect("expected transformed Ellipse from RichSym");
    assert!(
        ellipse_maj[0].abs() < 1e-3 && (ellipse_maj[1] - 126.0).abs() < 1e-2,
        "Ellipse major_axis must scale by 4.2 and rotate +90 deg, got {ellipse_maj:?}"
    );

    // Verify Spline emitted
    assert!(
        out.entities
            .iter()
            .any(|e| matches!(e.kind, CadEntityKind::Spline { .. })),
        "expected transformed Spline from RichSym"
    );

    // Verify MText emitted with $TAG$ override and rotated x_axis_dir
    let mtext_dir = out
        .entities
        .iter()
        .find_map(|e| match &e.kind {
            CadEntityKind::MText {
                x_axis_dir,
                raw_text,
                ..
            } if raw_text == "M-101" => Some(*x_axis_dir),
            _ => None,
        })
        .expect("expected transformed MText with substituted M-101 from RichSym");
    assert!(
        mtext_dir[0].abs() < 1e-6 && (mtext_dir[1] - 1.0).abs() < 1e-6,
        "MText x_axis_dir must rotate +90 deg to [0, 1, 0], got {mtext_dir:?}"
    );

    // Verify nested Insert (InnerMark) expanded its Line (and cycle terminated cleanly)
    let nested_lines = out
        .entities
        .iter()
        .filter(|e| matches!(e.kind, CadEntityKind::Line { .. }))
        .count();
    assert!(
        (1..=32).contains(&nested_lines),
        "expected bounded nested Insert expansion (>= 1 and <= 32 lines), got {nested_lines}"
    );
}

#[test]
fn slice4_r3_sheet_mutual_cycle_and_nested_minsert_visit_budget() {
    use xcad_dwg_sandbox::ir::CadBlock;

    // 1. Mutual cycle A -> B -> A must stop on ancestor stack (emitting exactly 2 lines, not 16+)
    let mut doc_cyc = CadDocument::new("dwg");
    doc_cyc.blocks.insert(
        "CycleA".to_string(),
        CadBlock {
            name: "CycleA".to_string(),
            base_pt: [0.0, 0.0, 0.0],
            entities: vec![
                CadEntity {
                    common: CadEntityCommon::default(),
                    kind: CadEntityKind::Line {
                        start: [0.0, 0.0, 0.0],
                        end: [100.0, 0.0, 0.0],
                    },
                },
                CadEntity {
                    common: CadEntityCommon::default(),
                    kind: CadEntityKind::Insert {
                        block_name: "CycleB".to_string(),
                        ins_pt: [0.0, 0.0, 0.0],
                        scale: [1.0, 1.0, 1.0],
                        rotation_rad: 0.0,
                        num_cols: 1,
                        num_rows: 1,
                        col_spacing: 0.0,
                        row_spacing: 0.0,
                        attribs: Vec::new(),
                    },
                },
            ],
        },
    );
    doc_cyc.blocks.insert(
        "CycleB".to_string(),
        CadBlock {
            name: "CycleB".to_string(),
            base_pt: [0.0, 0.0, 0.0],
            entities: vec![
                CadEntity {
                    common: CadEntityCommon::default(),
                    kind: CadEntityKind::Line {
                        start: [0.0, 0.0, 0.0],
                        end: [0.0, 100.0, 0.0],
                    },
                },
                CadEntity {
                    common: CadEntityCommon::default(),
                    kind: CadEntityKind::Insert {
                        block_name: "CycleA".to_string(),
                        ins_pt: [0.0, 0.0, 0.0],
                        scale: [1.0, 1.0, 1.0],
                        rotation_rad: 0.0,
                        num_cols: 1,
                        num_rows: 1,
                        col_spacing: 0.0,
                        row_spacing: 0.0,
                        attribs: Vec::new(),
                    },
                },
            ],
        },
    );

    let build_single_cell_sheet = |cell_text: &str| -> CadEntity {
        let mut w = BitWriter::new(23, "ANSI_1252");
        w.write_basic_header(1.0);
        w.write_rc(4);
        w.write_rc(1);
        w.write_rc(0);
        for _ in 0..3 {
            w.write_rc(1);
            w.write_rc(2);
        }
        w.write_rc(1);
        w.write_rc(1);
        w.write_rc(2);
        w.write_rc(0);
        w.write_bd(100.0);
        w.write_rc(0);
        w.write_rc(1);
        w.write_bs(0);
        w.write_rc(1);
        w.write_rc(0);
        w.write_string("");
        w.write_rc(1);
        w.write_rc(0);
        w.write_bs(1);
        w.write_rc(1);
        w.write_rc(1);
        w.write_rc(0);
        w.write_rc(1);
        w.write_rc(2);
        w.write_rc(0);
        w.write_bd(500.0);
        w.write_bs(1);
        w.write_rc(1);
        w.write_rc(1);
        w.write_rc(2);
        w.write_rc(0);
        w.write_bd(500.0);
        w.write_rc(0);
        w.write_bs(0);
        w.write_rc(1);
        w.write_bs(0);
        w.write_rc(1);
        w.write_rc(0);
        w.write_string(cell_text);
        w.write_bd(500.0);
        w.write_rc(7);
        w.write_3bd([0.0, 0.0, 0.0]);
        w.write_bd(0.0);
        w.write_rc(0);
        wrap_custom(w.finish(AecClassKind::Sheet))
    };

    let out_cyc = expand_custom_entity(
        &build_single_cell_sheet("^B{BLOCK=CycleA;FLAG=0}"),
        &doc_cyc,
    );
    assert!(!out_cyc.used_proxy_fallback);
    let cyc_lines = out_cyc
        .entities
        .iter()
        .filter(|e| matches!(e.kind, CadEntityKind::Line { .. }))
        .count();
    assert_eq!(
        cyc_lines, 2,
        "A -> B -> A mutual cycle must stop immediately on ancestor stack (expected 2 lines, got {cyc_lines})"
    );

    // 2. Exponential nested MINSERT bomb (16x16)^3 = 16,777,216 leaf visits with empty leaf
    // MUST abort cleanly on shared total block-visit budget without stalling.
    let mut doc_bomb = CadDocument::new("dwg");
    doc_bomb.blocks.insert(
        "Leaf".to_string(),
        CadBlock {
            name: "Leaf".to_string(),
            base_pt: [0.0, 0.0, 0.0],
            entities: Vec::new(),
        },
    );
    for (name, child) in [("Mid2", "Leaf"), ("Mid1", "Mid2"), ("BombRoot", "Mid1")] {
        doc_bomb.blocks.insert(
            name.to_string(),
            CadBlock {
                name: name.to_string(),
                base_pt: [0.0, 0.0, 0.0],
                entities: vec![CadEntity {
                    common: CadEntityCommon::default(),
                    kind: CadEntityKind::Insert {
                        block_name: child.to_string(),
                        ins_pt: [0.0, 0.0, 0.0],
                        scale: [1.0, 1.0, 1.0],
                        rotation_rad: 0.0,
                        num_cols: 16,
                        num_rows: 16,
                        col_spacing: 10.0,
                        row_spacing: 10.0,
                        attribs: Vec::new(),
                    },
                }],
            },
        );
    }
    let out_bomb = expand_custom_entity(
        &build_single_cell_sheet("^B{BLOCK=BombRoot;FLAG=0}"),
        &doc_bomb,
    );
    assert!(
        out_bomb.entities.is_empty(),
        "nested MINSERT bomb exceeding shared visit budget must abort cleanly"
    );
}

#[test]
fn slice4_r3_sheet_oob_merge_bulge_width_bbox_and_anisotropic_circle_arc() {
    use std::f64::consts::FRAC_PI_2;
    use xcad_dwg_sandbox::ir::{CadBlock, CadPolylineVertex};

    let mut doc = CadDocument::new("dwg");

    // 1. 2-vertex horizontal semicircle (bulge=1.0 -> radius 50, height 50)
    doc.blocks.insert(
        "SemiSym".to_string(),
        CadBlock {
            name: "SemiSym".to_string(),
            base_pt: [0.0, 0.0, 0.0],
            entities: vec![CadEntity {
                common: CadEntityCommon::default(),
                kind: CadEntityKind::LwPolyline {
                    closed: false,
                    plinegen: false,
                    elevation: 0.0,
                    const_width: 0.0,
                    vertices: vec![
                        CadPolylineVertex {
                            x: 0.0,
                            y: 0.0,
                            bulge: 1.0,
                        },
                        CadPolylineVertex {
                            x: 100.0,
                            y: 0.0,
                            bulge: 0.0,
                        },
                    ],
                },
            }],
        },
    );

    // 2. Wide 2-vertex horizontal polyline (width=50 -> height=50, width=150)
    doc.blocks.insert(
        "WideLineSym".to_string(),
        CadBlock {
            name: "WideLineSym".to_string(),
            base_pt: [0.0, 0.0, 0.0],
            entities: vec![CadEntity {
                common: CadEntityCommon::default(),
                kind: CadEntityKind::LwPolyline {
                    closed: false,
                    plinegen: false,
                    elevation: 0.0,
                    const_width: 50.0,
                    vertices: vec![
                        CadPolylineVertex {
                            x: 0.0,
                            y: 0.0,
                            bulge: 0.0,
                        },
                        CadPolylineVertex {
                            x: 100.0,
                            y: 0.0,
                            bulge: 0.0,
                        },
                    ],
                },
            }],
        },
    );

    // 3. Anisotropic nested Insert (scale=[2, 1, 1]) containing Circle and Arc
    doc.blocks.insert(
        "UnitCircleArc".to_string(),
        CadBlock {
            name: "UnitCircleArc".to_string(),
            base_pt: [0.0, 0.0, 0.0],
            entities: vec![
                CadEntity {
                    common: CadEntityCommon::default(),
                    kind: CadEntityKind::Circle {
                        center: [0.0, 0.0, 0.0],
                        radius: 50.0,
                    },
                },
                CadEntity {
                    common: CadEntityCommon::default(),
                    kind: CadEntityKind::Arc {
                        center: [0.0, 0.0, 0.0],
                        radius: 40.0,
                        start_angle_rad: 0.0,
                        end_angle_rad: FRAC_PI_2,
                    },
                },
            ],
        },
    );
    doc.blocks.insert(
        "AnisoSym".to_string(),
        CadBlock {
            name: "AnisoSym".to_string(),
            base_pt: [0.0, 0.0, 0.0],
            entities: vec![CadEntity {
                common: CadEntityCommon::default(),
                kind: CadEntityKind::Insert {
                    block_name: "UnitCircleArc".to_string(),
                    ins_pt: [0.0, 0.0, 0.0],
                    scale: [2.0, 1.0, 1.0],
                    rotation_rad: 0.0,
                    num_cols: 1,
                    num_rows: 1,
                    col_spacing: 0.0,
                    row_spacing: 0.0,
                    attribs: Vec::new(),
                },
            }],
        },
    );

    // 2 rows x 2 cols, each cell 500 wide x 100 tall, plus 1 wholly out-of-bounds merge (r=10..12, c=10..12)
    let mut w = BitWriter::new(23, "ANSI_1252");
    w.write_basic_header(1.0);
    w.write_rc(4); // sheet_ver = 4
    w.write_rc(1); // default CellAttr ver=1
    w.write_rc(0);
    for _ in 0..3 {
        w.write_rc(1);
        w.write_rc(2); // hidden grid
    }
    // TitleHeader (hidden)
    w.write_rc(1);
    w.write_rc(1);
    w.write_rc(2);
    w.write_rc(0);
    w.write_bd(100.0);
    w.write_rc(0);
    w.write_rc(1);
    w.write_bs(0);
    w.write_rc(1);
    w.write_rc(0);
    w.write_string("");
    w.write_rc(1);
    w.write_rc(0);
    // 2 cols x 500
    w.write_bs(2);
    for _ in 0..2 {
        w.write_rc(1);
        w.write_rc(1);
        w.write_rc(0);
        w.write_rc(1);
        w.write_rc(2);
        w.write_rc(0);
        w.write_bd(500.0);
    }
    // 2 rows x 100
    w.write_bs(2);
    for _ in 0..2 {
        w.write_rc(1);
        w.write_rc(1);
        w.write_rc(2);
        w.write_rc(0);
        w.write_bd(100.0);
        w.write_rc(0);
    }
    // 1 wholly out-of-bounds merge (r0=10, c0=10, r1=12, c1=12)
    w.write_bs(1);
    w.write_rc(1); // merge.cell ver=1
    w.write_bs(0);
    w.write_rc(1);
    w.write_rc(0);
    w.write_string("GHOST_MERGE");
    w.write_rc(2); // merge ver=2 (4 x i16)
    w.write_bs(10);
    w.write_bs(10);
    w.write_bs(12);
    w.write_bs(12);
    // 4 grid cells (row-major: (0,0), (0,1), (1,0), (1,1))
    for text in [
        "^B{BLOCK=SemiSym;FLAG=0}",
        "^B{BLOCK=WideLineSym;FLAG=0}",
        "^B{BLOCK=AnisoSym;FLAG=0}",
        "CELL_1_1",
    ] {
        w.write_rc(1);
        w.write_bs(0);
        w.write_rc(1);
        w.write_rc(0);
        w.write_string(text);
    }
    w.write_bd(100.0);
    w.write_rc(7); // BottomLeft
    w.write_3bd([0.0, 0.0, 0.0]);
    w.write_bd(0.0);
    w.write_rc(0);

    let out = expand_custom_entity(&wrap_custom(w.finish(AecClassKind::Sheet)), &doc);
    assert!(!out.used_proxy_fallback);

    // 1. Out-of-bounds merge must NOT hijack cell (1,1)
    let texts: Vec<&str> = out
        .entities
        .iter()
        .filter_map(|e| match &e.kind {
            CadEntityKind::Text { raw_text, .. } => Some(raw_text.as_str()),
            _ => None,
        })
        .collect();
    assert!(
        texts.contains(&"CELL_1_1") && !texts.contains(&"GHOST_MERGE"),
        "wholly out-of-bounds merge must be ignored without hijacking cell (1,1), texts={texts:?}"
    );

    // 2. SemiSym (bulge=1.0, height=50) in 500x100 cell -> inner_h=84 -> scale=1.68 -> chord=168 (not 484!)
    let semi_chord = out
        .entities
        .iter()
        .find_map(|e| match &e.kind {
            CadEntityKind::LwPolyline {
                const_width,
                vertices,
                ..
            } if *const_width == 0.0 && vertices.len() == 2 && vertices[0].bulge.abs() > 0.5 => {
                Some((vertices[1].x - vertices[0].x).hypot(vertices[1].y - vertices[0].y))
            }
            _ => None,
        })
        .expect("expected SemiSym bulged polyline");
    assert!(
        semi_chord < 200.0,
        "bulged semicircle bbox must include arc sagitta (chord={semi_chord}, expected ~168)"
    );

    // 3. WideLineSym (const_width=50) in 500x100 cell -> emitted const_width <= 85 (not 242!)
    let wide_w = out
        .entities
        .iter()
        .find_map(|e| match &e.kind {
            CadEntityKind::LwPolyline { const_width, .. } if *const_width > 1.0 => {
                Some(*const_width)
            }
            _ => None,
        })
        .expect("expected WideLineSym polyline");
    assert!(
        wide_w <= 90.0,
        "wide polyline bbox must include half-stroke-width (emitted const_width={wide_w}, expected ~84)"
    );

    // 4. AnisoSym (scale=[2,1,1]) Circle & Arc must emit as Ellipse (ratio=0.5), NOT Circle/Arc
    assert!(
        !out.entities.iter().any(|e| matches!(
            e.kind,
            CadEntityKind::Circle { .. } | CadEntityKind::Arc { .. }
        )),
        "non-uniformly scaled Circle/Arc must emit as Ellipse"
    );
    let ellipses: Vec<(f64, f64)> = out
        .entities
        .iter()
        .filter_map(|e| match &e.kind {
            CadEntityKind::Ellipse {
                axis_ratio,
                start_param,
                end_param,
                ..
            } => Some((*axis_ratio, (end_param - start_param).abs())),
            _ => None,
        })
        .collect();
    assert_eq!(
        ellipses.len(),
        2,
        "expected 2 Ellipses (from Circle + Arc), got {ellipses:?}"
    );
    for (ratio, _) in &ellipses {
        assert!(
            (*ratio - 0.5).abs() < 1e-4,
            "expected axis_ratio 0.5 for 2:1 scaled Circle/Arc, got {ratio}"
        );
    }
    assert!(
        ellipses
            .iter()
            .any(|(_, sweep)| (*sweep - std::f64::consts::TAU).abs() < 1e-4),
        "expected full-circle Ellipse with sweep TAU, got {ellipses:?}"
    );
    assert!(
        ellipses
            .iter()
            .any(|(_, sweep)| (*sweep - FRAC_PI_2).abs() < 1e-4),
        "expected quarter-arc Ellipse with sweep FRAC_PI_2, got {ellipses:?}"
    );
}

#[test]
fn slice4_r4_sheet_vertex_cap_blocks_large_polyline_dos() {
    use xcad_dwg_sandbox::ir::{CadBlock, CadPolylineVertex};

    let mut doc = CadDocument::new("dwg");
    // Single 20,000-vertex polyline repeated across 60 cells = 1,200,000 > 1,000,000 vertex cap
    // (only 60 entities, well below the 200,000 entity cap!).
    let dense_verts: Vec<CadPolylineVertex> = (0..20_000)
        .map(|i| CadPolylineVertex {
            x: (i % 100) as f64,
            y: (i / 100) as f64,
            bulge: 0.0,
        })
        .collect();
    doc.blocks.insert(
        "HeavyPoly".to_string(),
        CadBlock {
            name: "HeavyPoly".to_string(),
            base_pt: [0.0, 0.0, 0.0],
            entities: vec![CadEntity {
                common: CadEntityCommon::default(),
                kind: CadEntityKind::LwPolyline {
                    closed: false,
                    plinegen: false,
                    elevation: 0.0,
                    const_width: 0.0,
                    vertices: dense_verts,
                },
            }],
        },
    );

    let n_cols: u16 = 60;
    let mut w = BitWriter::new(23, "ANSI_1252");
    w.write_basic_header(1.0);
    w.write_rc(4);
    w.write_rc(1);
    w.write_rc(0);
    for _ in 0..3 {
        w.write_rc(1);
        w.write_rc(2);
    }
    w.write_rc(1);
    w.write_rc(1);
    w.write_rc(2);
    w.write_rc(0);
    w.write_bd(100.0);
    w.write_rc(0);
    w.write_rc(1);
    w.write_bs(0);
    w.write_rc(1);
    w.write_rc(0);
    w.write_string("");
    w.write_rc(1);
    w.write_rc(0);
    w.write_bs(n_cols);
    for _ in 0..n_cols {
        w.write_rc(1);
        w.write_rc(1);
        w.write_rc(0);
        w.write_rc(1);
        w.write_rc(2);
        w.write_rc(0);
        w.write_bd(200.0);
    }
    w.write_bs(1);
    w.write_rc(1);
    w.write_rc(1);
    w.write_rc(2);
    w.write_rc(0);
    w.write_bd(200.0);
    w.write_rc(0);
    w.write_bs(0);
    for _ in 0..n_cols {
        w.write_rc(1);
        w.write_bs(0);
        w.write_rc(1);
        w.write_rc(0);
        w.write_string("^B{BLOCK=HeavyPoly;FLAG=0}");
    }
    w.write_bd(200.0);
    w.write_rc(7);
    w.write_3bd([0.0, 0.0, 0.0]);
    w.write_bd(0.0);
    w.write_rc(0);

    let out = expand_custom_entity(&wrap_custom(w.finish(AecClassKind::Sheet)), &doc);
    assert!(
        out.entities.is_empty(),
        "schedule table exceeding 1,000,000 total vertices must be rejected cleanly, got {} entities",
        out.entities.len()
    );
}

#[test]
fn slice4_r4_sheet_visibility_layer_handles_and_anisotropic_bulge_tessellation() {
    use xcad_dwg_sandbox::ir::{CadBlock, CadHatchLoop, CadLayer, CadPolylineVertex};

    let mut doc = CadDocument::new("dwg");
    doc.layers.push(CadLayer {
        name: "OFF_LAYER".to_string(),
        visible: false,
        frozen: false,
        ..CadLayer::default()
    });
    doc.layers.push(CadLayer {
        name: "FROZEN_LAYER".to_string(),
        visible: true,
        frozen: true,
        ..CadLayer::default()
    });

    doc.blocks.insert(
        "HiddenChild".to_string(),
        CadBlock {
            name: "HiddenChild".to_string(),
            base_pt: [0.0, 0.0, 0.0],
            entities: vec![CadEntity {
                common: CadEntityCommon {
                    handle: 0x1111,
                    ..CadEntityCommon::default()
                },
                kind: CadEntityKind::Line {
                    start: [0.0, 0.0, 0.0],
                    end: [50_000.0, 50_000.0, 0.0],
                },
            }],
        },
    );

    // Block with visible 100x100 polyline (handle=0xDEAD), plus invisible & off/frozen outliers
    doc.blocks.insert(
        "VisFilterSym".to_string(),
        CadBlock {
            name: "VisFilterSym".to_string(),
            base_pt: [0.0, 0.0, 0.0],
            entities: vec![
                CadEntity {
                    common: CadEntityCommon {
                        handle: 0xDEAD,
                        ..CadEntityCommon::default()
                    },
                    kind: CadEntityKind::LwPolyline {
                        closed: true,
                        plinegen: false,
                        elevation: 0.0,
                        const_width: 0.0,
                        vertices: vec![
                            CadPolylineVertex {
                                x: 0.0,
                                y: 0.0,
                                bulge: 0.0,
                            },
                            CadPolylineVertex {
                                x: 100.0,
                                y: 0.0,
                                bulge: 0.0,
                            },
                            CadPolylineVertex {
                                x: 100.0,
                                y: 100.0,
                                bulge: 0.0,
                            },
                            CadPolylineVertex {
                                x: 0.0,
                                y: 100.0,
                                bulge: 0.0,
                            },
                        ],
                    },
                },
                CadEntity {
                    common: CadEntityCommon {
                        handle: 0xBEEF,
                        invisible: true,
                        ..CadEntityCommon::default()
                    },
                    kind: CadEntityKind::Line {
                        start: [0.0, 0.0, 0.0],
                        end: [50_000.0, 50_000.0, 0.0],
                    },
                },
                CadEntity {
                    common: CadEntityCommon {
                        handle: 0x2222,
                        layer: "OFF_LAYER".to_string(),
                        ..CadEntityCommon::default()
                    },
                    kind: CadEntityKind::Insert {
                        block_name: "HiddenChild".to_string(),
                        ins_pt: [0.0, 0.0, 0.0],
                        scale: [1.0, 1.0, 1.0],
                        rotation_rad: 0.0,
                        num_cols: 1,
                        num_rows: 1,
                        col_spacing: 0.0,
                        row_spacing: 0.0,
                        attribs: Vec::new(),
                    },
                },
                CadEntity {
                    common: CadEntityCommon {
                        handle: 0x3333,
                        layer: "FROZEN_LAYER".to_string(),
                        ..CadEntityCommon::default()
                    },
                    kind: CadEntityKind::Insert {
                        block_name: "HiddenChild".to_string(),
                        ins_pt: [0.0, 0.0, 0.0],
                        scale: [1.0, 1.0, 1.0],
                        rotation_rad: 0.0,
                        num_cols: 1,
                        num_rows: 1,
                        col_spacing: 0.0,
                        row_spacing: 0.0,
                        attribs: Vec::new(),
                    },
                },
            ],
        },
    );

    // Anisotropic nested Insert containing bulged LwPolyline and bulged Hatch loop
    doc.blocks.insert(
        "BulgedChild".to_string(),
        CadBlock {
            name: "BulgedChild".to_string(),
            base_pt: [0.0, 0.0, 0.0],
            entities: vec![
                CadEntity {
                    common: CadEntityCommon {
                        handle: 0x4444,
                        ..CadEntityCommon::default()
                    },
                    kind: CadEntityKind::LwPolyline {
                        closed: false,
                        plinegen: false,
                        elevation: 0.0,
                        const_width: 0.0,
                        vertices: vec![
                            CadPolylineVertex {
                                x: 0.0,
                                y: 0.0,
                                bulge: 1.0,
                            },
                            CadPolylineVertex {
                                x: 100.0,
                                y: 0.0,
                                bulge: 0.0,
                            },
                        ],
                    },
                },
                CadEntity {
                    common: CadEntityCommon {
                        handle: 0x5555,
                        ..CadEntityCommon::default()
                    },
                    kind: CadEntityKind::Hatch {
                        is_solid: true,
                        hatch_style: 0,
                        elevation: 0.0,
                        pattern_name: "SOLID".to_string(),
                        loops: vec![CadHatchLoop {
                            closed: true,
                            vertices: vec![
                                CadPolylineVertex {
                                    x: 0.0,
                                    y: 0.0,
                                    bulge: 1.0,
                                },
                                CadPolylineVertex {
                                    x: 100.0,
                                    y: 0.0,
                                    bulge: 1.0,
                                },
                            ],
                        }],
                        def_lines: Vec::new(),
                    },
                },
            ],
        },
    );
    doc.blocks.insert(
        "AnisoBulgeSym".to_string(),
        CadBlock {
            name: "AnisoBulgeSym".to_string(),
            base_pt: [0.0, 0.0, 0.0],
            entities: vec![CadEntity {
                common: CadEntityCommon::default(),
                kind: CadEntityKind::Insert {
                    block_name: "BulgedChild".to_string(),
                    ins_pt: [0.0, 0.0, 0.0],
                    scale: [2.0, 1.0, 1.0],
                    rotation_rad: 0.0,
                    num_cols: 1,
                    num_rows: 1,
                    col_spacing: 0.0,
                    row_spacing: 0.0,
                    attribs: Vec::new(),
                },
            }],
        },
    );

    let make_2col_sheet = |invisible: bool| -> CadEntity {
        let mut w = BitWriter::new(23, "ANSI_1252");
        w.write_basic_header(1.0);
        w.write_rc(4);
        w.write_rc(1);
        w.write_rc(0);
        for _ in 0..3 {
            w.write_rc(1);
            w.write_rc(2);
        }
        w.write_rc(1);
        w.write_rc(1);
        w.write_rc(2);
        w.write_rc(0);
        w.write_bd(100.0);
        w.write_rc(0);
        w.write_rc(1);
        w.write_bs(0);
        w.write_rc(1);
        w.write_rc(0);
        w.write_string("");
        w.write_rc(1);
        w.write_rc(0);
        w.write_bs(2);
        for _ in 0..2 {
            w.write_rc(1);
            w.write_rc(1);
            w.write_rc(0);
            w.write_rc(1);
            w.write_rc(2);
            w.write_rc(0);
            w.write_bd(500.0);
        }
        w.write_bs(1);
        w.write_rc(1);
        w.write_rc(1);
        w.write_rc(2);
        w.write_rc(0);
        w.write_bd(500.0);
        w.write_rc(0);
        w.write_bs(0);
        for txt in [
            "^B{BLOCK=VisFilterSym;FLAG=0}",
            "^B{BLOCK=AnisoBulgeSym;FLAG=0}",
        ] {
            w.write_rc(1);
            w.write_bs(0);
            w.write_rc(1);
            w.write_rc(0);
            w.write_string(txt);
        }
        w.write_bd(500.0);
        w.write_rc(7);
        w.write_3bd([0.0, 0.0, 0.0]);
        w.write_bd(0.0);
        w.write_rc(0);
        let mut ent = wrap_custom(w.finish(AecClassKind::Sheet));
        ent.common.invisible = invisible;
        ent
    };

    // 1. Invisible Sheet must return 0 entities
    let out_inv = expand_custom_entity(&make_2col_sheet(true), &doc);
    assert!(
        out_inv.entities.is_empty(),
        "Sheet with common.invisible=true must emit 0 entities"
    );

    // 2. Visible Sheet: hidden/off/frozen entities excluded from both bbox and output; handles zeroed
    let out_vis = expand_custom_entity(&make_2col_sheet(false), &doc);
    assert!(!out_vis.used_proxy_fallback && !out_vis.entities.is_empty());
    assert!(
        !out_vis
            .entities
            .iter()
            .any(|e| matches!(e.kind, CadEntityKind::Line { .. })),
        "invisible / OFF_LAYER / FROZEN_LAYER lines must not be emitted"
    );
    assert!(
        out_vis.entities.iter().all(|e| e.common.handle == 0),
        "all flattened symbol entities must have handle == 0 to avoid polyline_vertex_widths collision"
    );
    let sq_span = out_vis
        .entities
        .iter()
        .find_map(|e| match &e.kind {
            CadEntityKind::LwPolyline {
                closed: true,
                vertices,
                ..
            } if vertices.len() == 4 => Some((vertices[1].x - vertices[0].x).abs()),
            _ => None,
        })
        .expect("expected VisFilterSym square");
    assert!(
        sq_span > 350.0,
        "hidden/off/frozen outliers must not inflate block bbox (sq_span={sq_span}, expected ~420)"
    );

    // 3. AnisoBulgeSym: bulged LwPolyline and bulged Hatch loop must be tessellated (bulge == 0.0)
    let aniso_pl = out_vis
        .entities
        .iter()
        .find_map(|e| match &e.kind {
            CadEntityKind::LwPolyline {
                closed: false,
                vertices,
                ..
            } => Some(vertices),
            _ => None,
        })
        .expect("expected tessellated anisotropic LwPolyline");
    assert!(
        aniso_pl.len() > 4 && aniso_pl.iter().all(|v| v.bulge == 0.0),
        "anisotropic bulged LwPolyline must be tessellated with bulge=0.0, len={}",
        aniso_pl.len()
    );
    let aniso_hatch_loop = out_vis
        .entities
        .iter()
        .find_map(|e| match &e.kind {
            CadEntityKind::Hatch { loops, .. } if !loops.is_empty() => Some(&loops[0].vertices),
            _ => None,
        })
        .expect("expected tessellated anisotropic Hatch loop");
    assert!(
        aniso_hatch_loop.len() > 8 && aniso_hatch_loop.iter().all(|v| v.bulge == 0.0),
        "anisotropic bulged Hatch loop must be tessellated with bulge=0.0, len={}",
        aniso_hatch_loop.len()
    );
}

#[test]
fn wave2_dimension_angle_before_dist_and_paper_scale_offset() {
    let doc = CadDocument::new("dwg");

    // 1. Horizontal Dimension2: unitScale=150, dimAngle=0, dimLineDist=-14.9678 -> y ≈ -2245.17 mm
    let mut w = BitWriter::new(23, "ANSI_1252");
    w.write_basic_header(150.0);
    w.write_rc(1); // dim_ver = 1 (< 2)
    w.write_3bd([0.0, 0.0, 0.0]); // base_pt
    w.write_bd(0.0); // dim_angle = 0 rad (horizontal)
    w.write_bd(-14.9678); // dim_line_dist in paper mm -> -2245.17 mm world
    w.push_handle(0);
    w.write_bs(2);
    w.write_bd(8400.0);
    w.write_bd(8400.0);
    w.write_bs(4); // dim_flags: override present
    w.write_bs(1); // 1 override
    w.write_bs(0); // idx 0
    w.write_string("<> mm");
    let out = expand_custom_entity(&wrap_custom(w.finish(AecClassKind::Dimension2)), &doc);
    assert!(!out.used_proxy_fallback);
    let main_line = out
        .entities
        .iter()
        .find_map(|e| match e.kind {
            CadEntityKind::Line { start, end } => Some((start, end)),
            _ => None,
        })
        .expect("expected main dimension line");
    assert!(
        (main_line.0[1] - main_line.1[1]).abs() < 1e-6,
        "horizontal dimension line must stay horizontal: {main_line:?}"
    );
    assert!(
        (main_line.0[1] - (-14.9678 * 150.0)).abs() < 1e-3,
        "expected y ≈ -2245.17 mm, got {}",
        main_line.0[1]
    );
    for ent in &out.entities {
        if let CadEntityKind::Line { start, end } = ent.kind {
            let dx = (end[0] - start[0]).abs();
            let dy = (end[1] - start[1]).abs();
            let len = dx.hypot(dy);
            if len > 2000.0 {
                assert!(
                    dx.min(dy) / len <= 0.02,
                    "dimension line must be orthogonal, got dx={dx}, dy={dy}"
                );
            }
        }
    }
    let labels: Vec<&str> = out
        .entities
        .iter()
        .filter_map(|e| match &e.kind {
            CadEntityKind::Text { raw_text, .. } => Some(raw_text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(labels, vec!["8400 mm", "8400"]);

    // 2. Legacy Dimension (dim_ver = 1 < 2 with extra double), vertical (90 deg), dim_line_dist = 15 mm
    let mut w_leg = BitWriter::new(23, "ANSI_1252");
    w_leg.write_rc(3); // kernel_ver = 3
    w_leg.write_bd(100.0); // unit_scale
    w_leg.write_bd(0.0); // base_elev
    w_leg.write_rc(1); // dim_ver = 1 (< 2)
    w_leg.write_3bd([1000.0, 2000.0, 0.0]);
    w_leg.write_bd(std::f64::consts::FRAC_PI_2); // dim_angle = 90 deg -> U=(0,1), N=(-1,0)
    w_leg.write_bd(15.0); // dim_line_dist = 15 mm paper -> world offset 1500 mm -> x = -500
    w_leg.write_bd(42.0); // legacy dim_ver < 2 extra f64
    w_leg.push_handle(0);
    w_leg.write_bs(2);
    w_leg.write_bd(3600.0);
    w_leg.write_bd(4200.0);
    w_leg.write_bs(0);
    let out_leg = expand_custom_entity(&wrap_custom(w_leg.finish(AecClassKind::Dimension)), &doc);
    assert!(!out_leg.used_proxy_fallback);
    let leg_line = out_leg
        .entities
        .iter()
        .find_map(|e| match e.kind {
            CadEntityKind::Line { start, end } => Some((start, end)),
            _ => None,
        })
        .expect("expected vertical main dimension line");
    assert!(
        (leg_line.0[0] - (-500.0)).abs() < 1e-3 && (leg_line.1[0] - (-500.0)).abs() < 1e-3,
        "expected vertical dim line at x=-500, got {leg_line:?}"
    );
    assert!(
        (leg_line.0[1] - 1800.0).abs() < 1e-3 && (leg_line.1[1] - 10000.0).abs() < 1e-3,
        "expected vertical dim line y in [1800..10000], got {leg_line:?}"
    );
}

#[test]
fn wave2_space_room_labels_and_empty_name_outline_loop() {
    let doc = CadDocument::new("dwg");

    // 1. Named Space emits roomName + roomNum texts and suppresses outer loop
    let mut w_named = BitWriter::new(23, "ANSI_1252");
    w_named.write_basic_header(150.0);
    w_named.write_rc(5); // sp_ver = 5 (< 7 -> no sub_ver)
    w_named.write_bs(0); // space_flags
    w_named.write_3bd([10000.0, 20000.0, 0.0]);
    w_named.write_string("1024");
    w_named.write_string("AREA");
    for _ in 0..10 {
        w_named.write_bd(0.0);
    }
    w_named.write_curve_loop_2d(
        true,
        &[
            ([0.0, 0.0], 0.0),
            ([5000.0, 0.0], 0.0),
            ([5000.0, 4000.0], 0.0),
            ([0.0, 4000.0], 0.0),
        ],
    );
    let out_named = expand_custom_entity(&wrap_custom(w_named.finish(AecClassKind::Space)), &doc);
    assert!(!out_named.used_proxy_fallback);
    let texts: Vec<&str> = out_named
        .entities
        .iter()
        .filter_map(|e| match &e.kind {
            CadEntityKind::Text { raw_text, .. } => Some(raw_text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(texts, vec!["1024", "AREA"]);
    assert!(
        !out_named
            .entities
            .iter()
            .any(|e| matches!(e.kind, CadEntityKind::LwPolyline { .. })),
        "named Space must suppress outerLoop polyline"
    );

    // 2. Unnamed Space emits closed outerLoop polyline
    let mut w_anon = BitWriter::new(23, "ANSI_1252");
    w_anon.write_basic_header(150.0);
    w_anon.write_rc(5);
    w_anon.write_bs(0);
    w_anon.write_3bd([1000.0, 1000.0, 0.0]);
    w_anon.write_string("");
    w_anon.write_string("");
    for _ in 0..10 {
        w_anon.write_bd(0.0);
    }
    w_anon.write_curve_loop_2d(
        true,
        &[
            ([0.0, 0.0], 0.0),
            ([6000.0, 0.0], 0.0),
            ([6000.0, 4000.0], 0.0),
            ([0.0, 4000.0], 0.0),
        ],
    );
    let out_anon = expand_custom_entity(&wrap_custom(w_anon.finish(AecClassKind::Space)), &doc);
    assert!(!out_anon.used_proxy_fallback);
    assert!(
        out_anon.entities.iter().any(|e| matches!(
            &e.kind,
            CadEntityKind::LwPolyline {
                closed: true,
                vertices,
                ..
            } if vertices.len() == 4
        )),
        "unnamed Space must emit closed 4-vertex outerLoop polyline"
    );
}

#[test]
fn wave2_mep_and_arch_classes_expand_cleanly() {
    let mut doc = CadDocument::new("dwg");
    doc.block_handle_names
        .insert(0x1F20, "VALVE_SYM_2D".to_string());
    doc.block_handle_names
        .insert(0x1CC3, "EQUIP_SYM_2D".to_string());
    doc.block_handle_names
        .insert(0x4D64, "DRAIN_SYM_2D".to_string());

    // 1. PipeValve with 2D block handle -> Insert
    let mut w_pv = BitWriter::new(23, "ANSI_1252");
    w_pv.write_basic_header(150.0);
    w_pv.write_rc(1); // bv = 1
    w_pv.write_rc(0); // base_flag
    w_pv.write_3bd([5000.0, -2000.0, 0.0]);
    w_pv.write_3bd([0.0, 1.0, 0.0]); // 90 deg
    w_pv.push_handle(0); // host_pipe_id
    w_pv.write_rc(1); // vv = 1
    w_pv.push_handle(0x1F20); // block_2d_id
    w_pv.push_handle(0); // block_3d_id
    w_pv.write_string("V1");
    w_pv.write_bd(240.0);
    w_pv.write_bd(120.0);
    let out_pv = expand_custom_entity(&wrap_custom(w_pv.finish(AecClassKind::PipeValve)), &doc);
    assert!(matches!(
        &out_pv.entities[0].kind,
        CadEntityKind::Insert {
            block_name,
            ins_pt,
            rotation_rad,
            ..
        } if block_name == "VALVE_SYM_2D"
            && (ins_pt[0] - 5000.0).abs() < 1e-6
            && (*rotation_rad - std::f64::consts::FRAC_PI_2).abs() < 1e-6
    ));

    // 2. PipeValve without block handle -> bowtie fallback (4 lines + label)
    let mut w_pv2 = BitWriter::new(23, "ANSI_1252");
    w_pv2.write_basic_header(100.0);
    w_pv2.write_rc(1);
    w_pv2.write_rc(0);
    w_pv2.write_3bd([1000.0, 2000.0, 0.0]);
    w_pv2.write_3bd([1.0, 0.0, 0.0]);
    w_pv2.push_handle(0);
    w_pv2.write_rc(1);
    w_pv2.push_handle(0);
    w_pv2.push_handle(0);
    w_pv2.write_string("DN100");
    w_pv2.write_bd(200.0);
    w_pv2.write_bd(100.0);
    let out_pv2 = expand_custom_entity(&wrap_custom(w_pv2.finish(AecClassKind::PipeValve)), &doc);
    assert_eq!(out_pv2.entities.len(), 5);

    // 3. Equipment mode=0 (with 2D block) and mode=1 (with 2D block)
    let mut w_eq0 = BitWriter::new(23, "ANSI_1252");
    w_eq0.write_basic_header(150.0);
    w_eq0.write_rc(1);
    w_eq0.write_rc(1);
    w_eq0.write_rc(0); // mode 0
    w_eq0.write_string("");
    w_eq0.write_rc(3);
    w_eq0.write_string("HYDRANT");
    w_eq0.write_3bd([12000.0, -8000.0, 0.0]);
    w_eq0.write_3bd([12000.0, -8000.0, 0.0]);
    w_eq0.write_3bd([-1.0, 0.0, 0.0]);
    w_eq0.push_handle(0x1CC3);
    let out_eq0 = expand_custom_entity(&wrap_custom(w_eq0.finish(AecClassKind::Equipment)), &doc);
    assert!(matches!(
        &out_eq0.entities[0].kind,
        CadEntityKind::Insert { block_name, .. } if block_name == "EQUIP_SYM_2D"
    ));

    let mut w_eq1 = BitWriter::new(23, "ANSI_1252");
    w_eq1.write_basic_header(150.0);
    w_eq1.write_rc(1);
    w_eq1.write_rc(1);
    w_eq1.write_rc(1); // mode 1
    for b in [1u8, 0, 1, 0, 0] {
        w_eq1.write_rc(b);
    }
    w_eq1.write_bd(0.0);
    w_eq1.write_3bd([22360.0, -2600.0, 0.0]);
    w_eq1.write_3bd([0.0, 1.0, 0.0]);
    w_eq1.push_handle(0);
    w_eq1.push_handle(0x4D64);
    let out_eq1 = expand_custom_entity(&wrap_custom(w_eq1.finish(AecClassKind::Equipment)), &doc);
    assert!(matches!(
        &out_eq1.entities[0].kind,
        CadEntityKind::Insert { block_name, .. } if block_name == "DRAIN_SYM_2D"
    ));

    // 4. PipeFitting
    let mut w_pf = BitWriter::new(23, "ANSI_1252");
    w_pf.write_basic_header(100.0);
    for b in [1u8, 0, 1, 1, 6, 1, 0, 0] {
        w_pf.write_rc(b);
    }
    w_pf.write_bd(0.0);
    w_pf.write_3bd([-7900.0, 300.0, 0.0]);
    let out_pf = expand_custom_entity(&wrap_custom(w_pf.finish(AecClassKind::PipeFitting)), &doc);
    assert_eq!(out_pf.entities.len(), 3);
    assert!(matches!(
        out_pf.entities[0].kind,
        CadEntityKind::Circle { center, .. } if (center[0] - (-7900.0)).abs() < 1e-6
    ));

    // 5. Handrail, PathArray, Apron
    let mut w_hr = BitWriter::new(23, "ANSI_1252");
    w_hr.write_basic_header(150.0);
    w_hr.write_rc(2);
    w_hr.write_rc(2);
    w_hr.write_rc(2);
    w_hr.write_rc(0);
    w_hr.write_bl(2);
    w_hr.write_3bd([0.0, 0.0, 0.0]);
    w_hr.write_bd(0.0);
    w_hr.write_3bd([3000.0, 0.0, 1200.0]);
    w_hr.write_bd(0.0);
    w_hr.write_bit(0);
    let out_hr = expand_custom_entity(&wrap_custom(w_hr.finish(AecClassKind::Handrail)), &doc);
    assert!(
        matches!(
            &out_hr.entities[0].kind,
            CadEntityKind::Line { start, end }
                if (start[2] - 0.0).abs() < 1e-6 && (end[2] - 1200.0).abs() < 1e-6
        ),
        "sloped 3D Handrail must emit 3D Line segments preserving per-vertex Z, got {:?}",
        out_hr.entities
    );

    // Constant-Z Handrail must keep compact LwPolyline representation
    let mut w_hr_flat = BitWriter::new(23, "ANSI_1252");
    w_hr_flat.write_basic_header(150.0);
    w_hr_flat.write_rc(2);
    w_hr_flat.write_rc(2);
    w_hr_flat.write_rc(2);
    w_hr_flat.write_rc(0);
    w_hr_flat.write_bl(2);
    w_hr_flat.write_3bd([0.0, 0.0, 500.0]);
    w_hr_flat.write_bd(0.0);
    w_hr_flat.write_3bd([3000.0, 0.0, 500.0]);
    w_hr_flat.write_bd(0.0);
    w_hr_flat.write_bit(0);
    let out_hr_flat =
        expand_custom_entity(&wrap_custom(w_hr_flat.finish(AecClassKind::Handrail)), &doc);
    assert!(matches!(
        &out_hr_flat.entities[0].kind,
        CadEntityKind::LwPolyline {
            closed: false,
            elevation,
            vertices,
            ..
        } if vertices.len() == 2 && (*elevation - 500.0).abs() < 1e-6
    ));

    let mut w_ap = BitWriter::new(23, "ANSI_1252");
    w_ap.write_basic_header(100.0);
    w_ap.write_rc(0);
    w_ap.write_bl(4);
    for p in [
        [0.0, 0.0, -100.0],
        [4000.0, 0.0, -100.0],
        [4000.0, 3000.0, -100.0],
        [0.0, 3000.0, -100.0],
    ] {
        w_ap.write_3bd(p);
        w_ap.write_bd(0.0);
    }
    w_ap.write_bit(1);
    let out_ap = expand_custom_entity(&wrap_custom(w_ap.finish(AecClassKind::Apron)), &doc);
    assert!(matches!(
        &out_ap.entities[0].kind,
        CadEntityKind::LwPolyline {
            closed: true,
            vertices,
            ..
        } if vertices.len() == 4
    ));

    // 6. NorthThumb
    let mut w_nt = BitWriter::new(23, "ANSI_1252");
    w_nt.write_basic_header(150.0);
    w_nt.write_rc(1);
    w_nt.write_2rd([10000.0, -5000.0]);
    w_nt.write_bd(12.0);
    w_nt.write_bd(std::f64::consts::FRAC_PI_2);
    let out_nt = expand_custom_entity(&wrap_custom(w_nt.finish(AecClassKind::NorthThumb)), &doc);
    assert_eq!(out_nt.entities.len(), 3);
    assert!(matches!(
        out_nt.entities[0].kind,
        CadEntityKind::Circle { radius, .. } if (radius - 1800.0).abs() < 1e-6
    ));
    assert!(out_nt.entities.iter().any(|e| matches!(
        &e.kind,
        CadEntityKind::Text { raw_text, .. } if raw_text == "N"
    )));
}

#[test]
fn wave2_optional_corpus_audit() {
    // Always verify registry roundtrip for all wave-2 classes so this test never skips.
    for kind in [
        AecClassKind::Space,
        AecClassKind::PipeFitting,
        AecClassKind::PipeValve,
        AecClassKind::Equipment,
        AecClassKind::Handrail,
        AecClassKind::PathArray,
        AecClassKind::MultiStair,
        AecClassKind::NorthThumb,
        AecClassKind::Apron,
    ] {
        assert_eq!(
            AecClassKind::from_dxf_name(kind.canonical_dxf_name()),
            Some(kind)
        );
    }

    for (env_key, ext) in [
        ("XCAD_BENCH_GARAGE_DWG", "dwg"),
        ("XCAD_BENCH_GARAGE_DXF", "dxf"),
    ] {
        let Ok(path) = std::env::var(env_key) else {
            continue;
        };
        if path.trim().is_empty() {
            continue;
        }
        let bytes = std::fs::read(&path).expect("failed to read benchmark file from env var");
        let doc = xcad_dwg_sandbox::parse_cad_bytes(
            &bytes,
            &xcad_dwg_sandbox::DwgSandboxConfig::default(),
        )
        .expect("parse_cad_bytes must succeed on benchmark file");

        // 1. Verify no unresolved CustomProxy remains for any newly registered class
        let mut unresolved_counts: std::collections::BTreeMap<String, usize> =
            std::collections::BTreeMap::new();
        let mut ar_axis_oblique = 0usize;
        let mut giant_texts = 0usize;
        let mut anomalous_lines = 0usize;
        let mut found_3cf4 = false;
        let mut found_ca98 = false;
        let mut ca98_in_bounds = 0usize;
        let mut dn_handles_in_bounds = std::collections::BTreeSet::new();

        let check_ent =
            |ent: &CadEntity,
             unresolved: &mut std::collections::BTreeMap<String, usize>,
             ar_axis_oblique: &mut usize,
             giant_texts: &mut usize,
             anomalous_lines: &mut usize,
             found_3cf4: &mut bool,
             found_ca98: &mut bool,
             ca98_in_bounds: &mut usize,
             dn_handles_in_bounds: &mut std::collections::BTreeSet<u64>| {
                if let CadEntityKind::CustomProxy(ref c) = ent.kind {
                    *unresolved.entry(c.dxf_class_name.clone()).or_insert(0) += 1;
                }
                let h = ent.common.handle;
                if h == 0x3CF4 {
                    *found_3cf4 = true;
                    if let CadEntityKind::Line { start, end } = ent.kind {
                        let dx = (end[0] - start[0]).abs();
                        let dy = (end[1] - start[1]).abs();
                        if dx > 2000.0 && dy < 1.0e-3 {
                            assert!(
                                start[1] < -2200.0 && start[1] > -2300.0,
                                "[{ext}] 0x3CF4 main dim line y={} must be near -2245.2",
                                start[1]
                            );
                        }
                    }
                }
                if h == 0xCA98 {
                    *found_ca98 = true;
                    let pt = match &ent.kind {
                        CadEntityKind::Line { start, .. } => Some([start[0], start[1]]),
                        CadEntityKind::Text { ins_pt, .. } => Some([ins_pt[0], ins_pt[1]]),
                        CadEntityKind::LwPolyline { vertices, .. } => {
                            vertices.first().map(|v| [v.x, v.y])
                        }
                        _ => None,
                    };
                    if let Some([x, y]) = pt {
                        if (6_873_800.0..=6_905_250.0).contains(&x)
                            && (-2_078_550.0..=-2_034_350.0).contains(&y)
                        {
                            *ca98_in_bounds += 1;
                        }
                    }
                }
                if matches!(h, 0x45F7 | 0x77C3 | 0x7CE1) {
                    let pt = match &ent.kind {
                        CadEntityKind::Text { ins_pt, .. } => Some([ins_pt[0], ins_pt[1]]),
                        CadEntityKind::Line { start, .. } => Some([start[0], start[1]]),
                        _ => None,
                    };
                    if let Some([x, y]) = pt {
                        if (6.3e6..=7.3e6).contains(&x) && (-2.3e6..=-1.4e6).contains(&y) {
                            dn_handles_in_bounds.insert(h);
                        }
                    }
                }

                let lyr_up = ent.common.layer.to_ascii_uppercase();
                if lyr_up == "AR_AXIS" || lyr_up == "AXIS" {
                    if let CadEntityKind::Line { start, end } = ent.kind {
                        let dx = (end[0] - start[0]).abs();
                        let dy = (end[1] - start[1]).abs();
                        let len = dx.hypot(dy);
                        let is_ortho = len <= 1e-6 || dx.min(dy) / len <= 0.02;
                        let is_jog45 = len < 8000.0 && (dx - dy).abs() / len <= 0.02;
                        if len > 2000.0 && !is_ortho && !is_jog45 {
                            *ar_axis_oblique += 1;
                        }
                    }
                }

                // Garage region anomalies
                match &ent.kind {
                    CadEntityKind::Line { start, end } => {
                        let min_x = start[0].min(end[0]);
                        let max_x = start[0].max(end[0]);
                        let min_y = start[1].min(end[1]);
                        let max_y = start[1].max(end[1]);
                        let in_garage = max_x >= 6.35e6
                            && min_x <= 7.25e6
                            && max_y >= -2.25e6
                            && min_y <= -1.40e6;
                        let len = (end[0] - start[0]).hypot(end[1] - start[1]);
                        if in_garage && len > 1_000_000.0 {
                            *anomalous_lines += 1;
                        }
                    }
                    CadEntityKind::Text { ins_pt, height, .. }
                    | CadEntityKind::MText { ins_pt, height, .. }
                        if (6.35e6..=7.25e6).contains(&ins_pt[0])
                            && (-2.25e6..=-1.40e6).contains(&ins_pt[1])
                            && *height > 50_000.0 =>
                    {
                        *giant_texts += 1;
                    }
                    _ => {}
                }
            };

        for blk in doc.blocks.values() {
            for ent in &blk.entities {
                check_ent(
                    ent,
                    &mut unresolved_counts,
                    &mut ar_axis_oblique,
                    &mut giant_texts,
                    &mut anomalous_lines,
                    &mut found_3cf4,
                    &mut found_ca98,
                    &mut ca98_in_bounds,
                    &mut dn_handles_in_bounds,
                );
            }
        }
        for lay in &doc.layouts {
            for ent in &lay.entities {
                check_ent(
                    ent,
                    &mut unresolved_counts,
                    &mut ar_axis_oblique,
                    &mut giant_texts,
                    &mut anomalous_lines,
                    &mut found_3cf4,
                    &mut found_ca98,
                    &mut ca98_in_bounds,
                    &mut dn_handles_in_bounds,
                );
            }
        }

        eprintln!(
            "[{ext}] audit: found_3cf4={found_3cf4}, found_ca98={found_ca98} (in_bounds={ca98_in_bounds}), dn_in_bounds={dn_handles_in_bounds:?}, ar_axis_oblique={ar_axis_oblique}, giant_texts={giant_texts}, anomalous_lines={anomalous_lines}, unresolved={unresolved_counts:?}"
        );
        // Assert 0 unresolved custom proxies across all classes covered by Wave-2 parity.
        for covered in [
            AecClassKind::Dimension,
            AecClassKind::Dimension2,
            AecClassKind::Space,
            AecClassKind::Equipment,
            AecClassKind::PipeFitting,
            AecClassKind::PipeValve,
            AecClassKind::Handrail,
            AecClassKind::PathArray,
            AecClassKind::NorthThumb,
            AecClassKind::Apron,
            AecClassKind::Sheet,
            AecClassKind::DrawingName,
            AecClassKind::LineStair,
            AecClassKind::RectStair,
        ] {
            let name = covered.canonical_dxf_name();
            let cnt = unresolved_counts.get(name).copied().unwrap_or(0);
            assert_eq!(
                cnt, 0,
                "[{ext}] expected 0 unresolved entities for covered class {covered:?}, got {cnt}"
            );
        }
        assert!(found_3cf4, "[{ext}] handle 0x3CF4 must be expanded");
        assert!(
            found_ca98 && ca98_in_bounds > 100,
            "[{ext}] handle 0xCA98 Sheet must decode in bounds (got {ca98_in_bounds})"
        );
        assert_eq!(
            dn_handles_in_bounds.len(),
            3,
            "[{ext}] handles 0x45F7, 0x77C3, 0x7CE1 must decode in garage bounds"
        );
        assert_eq!(
            ar_axis_oblique, 0,
            "[{ext}] expected 0 oblique spikes (>2000 mm) on AR_AXIS/AXIS"
        );
        assert_eq!(
            giant_texts, 0,
            "[{ext}] expected 0 giant texts (>50000 mm) in garage region"
        );
        assert_eq!(
            anomalous_lines, 0,
            "[{ext}] expected 0 anomalous lines (>1000000 mm) in garage region"
        );

        // Wave-2 visual-parity regression guards across expanded Model hierarchy:
        // V1: 0 giant (>200,000 mm) SOLID fills; V2: 0 oblique (>500,000 mm) lines;
        // V3: 0 runaway (>20,000 mm) lines on STAIR layers; V4: 0 giant (>200,000 mm) frames above roof.
        let blk_ci: std::collections::HashMap<String, &xcad_dwg_sandbox::CadBlock> = doc
            .blocks
            .iter()
            .map(|(k, v)| (k.to_ascii_uppercase(), v))
            .collect();
        let mut giant_solids = 0usize;
        let mut giant_oblique = 0usize;
        let mut runaway_stair_lines = 0usize;
        let mut above_roof_frames = 0usize;
        #[allow(clippy::too_many_arguments)]
        fn audit_model_tree(
            ents: &[CadEntity],
            m: [f64; 6],
            depth: usize,
            blk_ci: &std::collections::HashMap<String, &xcad_dwg_sandbox::CadBlock>,
            giant_solids: &mut usize,
            giant_oblique: &mut usize,
            runaway_stair_lines: &mut usize,
            above_roof_frames: &mut usize,
        ) {
            if depth > 12 {
                return;
            }
            let xf = |p: [f64; 2]| {
                [
                    m[0] * p[0] + m[1] * p[1] + m[2],
                    m[3] * p[0] + m[4] * p[1] + m[5],
                ]
            };
            for e in ents {
                if e.common.invisible {
                    continue;
                }
                match &e.kind {
                    CadEntityKind::Insert {
                        block_name,
                        ins_pt,
                        scale,
                        rotation_rad,
                        ..
                    } => {
                        if let Some(blk) = blk_ci.get(&block_name.to_ascii_uppercase()) {
                            let (sr, cr) = rotation_rad.sin_cos();
                            let a = cr * scale[0];
                            let b = -sr * scale[1];
                            let c = sr * scale[0];
                            let d = cr * scale[1];
                            let lx = ins_pt[0] - (a * blk.base_pt[0] + b * blk.base_pt[1]);
                            let ly = ins_pt[1] - (c * blk.base_pt[0] + d * blk.base_pt[1]);
                            let nm = [
                                m[0] * a + m[1] * c,
                                m[0] * b + m[1] * d,
                                m[0] * lx + m[1] * ly + m[2],
                                m[3] * a + m[4] * c,
                                m[3] * b + m[4] * d,
                                m[3] * lx + m[4] * ly + m[5],
                            ];
                            audit_model_tree(
                                &blk.entities,
                                nm,
                                depth + 1,
                                blk_ci,
                                giant_solids,
                                giant_oblique,
                                runaway_stair_lines,
                                above_roof_frames,
                            );
                        }
                    }
                    CadEntityKind::Solid { corners, .. } => {
                        let (mut x0, mut y0, mut x1, mut y1) =
                            (1e18f64, 1e18f64, -1e18f64, -1e18f64);
                        for p in corners {
                            let w = xf(*p);
                            x0 = x0.min(w[0]);
                            y0 = y0.min(w[1]);
                            x1 = x1.max(w[0]);
                            y1 = y1.max(w[1]);
                        }
                        if x1 >= 6.0e6
                            && x0 <= 7.5e6
                            && y1 >= -2.6e6
                            && y0 <= -1.2e6
                            && ((x1 - x0) > 200_000.0 || (y1 - y0) > 200_000.0)
                        {
                            *giant_solids += 1;
                        }
                    }
                    CadEntityKind::Line { start, end } => {
                        let a = xf([start[0], start[1]]);
                        let b = xf([end[0], end[1]]);
                        let dx = (b[0] - a[0]).abs();
                        let dy = (b[1] - a[1]).abs();
                        let len = dx.hypot(dy);
                        let in_view = a[0].max(b[0]) >= 6.0e6
                            && a[0].min(b[0]) <= 7.5e6
                            && a[1].max(b[1]) >= -2.6e6
                            && a[1].min(b[1]) <= -1.2e6;
                        if in_view && len > 500_000.0 && dx > 20_000.0 && dy > 20_000.0 {
                            *giant_oblique += 1;
                        }
                        if in_view
                            && len > 20_000.0
                            && e.common.layer.to_ascii_uppercase().contains("STAIR")
                        {
                            *runaway_stair_lines += 1;
                        }
                        if a[0].max(b[0]) >= 6.2e6
                            && a[0].min(b[0]) <= 7.2e6
                            && a[1].max(b[1]) > -1.48e6
                            && a[1].min(b[1]) < -1.0e6
                            && len > 200_000.0
                        {
                            *above_roof_frames += 1;
                        }
                    }
                    _ => {}
                }
            }
        }
        if let Some(model) = doc.layouts.iter().find(|l| !l.is_paper) {
            audit_model_tree(
                &model.entities,
                [1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
                0,
                &blk_ci,
                &mut giant_solids,
                &mut giant_oblique,
                &mut runaway_stair_lines,
                &mut above_roof_frames,
            );
        }
        assert_eq!(
            giant_solids, 0,
            "[{ext}] expected 0 giant (>200k mm) SOLID fills"
        );
        assert_eq!(
            giant_oblique, 0,
            "[{ext}] expected 0 giant (>500k mm) oblique lines"
        );
        assert_eq!(
            runaway_stair_lines, 0,
            "[{ext}] expected 0 runaway (>20k mm) STAIR lines"
        );
        assert_eq!(
            above_roof_frames, 0,
            "[{ext}] expected 0 giant (>200k mm) frames above roof"
        );

        // V6 regression guard on 0xCA98 schedule table: full inner grid (>=50 lines),
        // upscaled legend symbol geometry (>50 mm lines), and 0 $TEXTSTYLE$ leaks.
        let mut ca98_grid_lines = 0usize;
        let mut ca98_sym_lines = 0usize;
        let mut ca98_style_leaks = 0usize;
        if let Some(model) = doc.layouts.iter().find(|l| !l.is_paper) {
            for e in &model.entities {
                match &e.kind {
                    CadEntityKind::Line { start, end }
                        if (6_873_500.0..=6_905_500.0).contains(&start[0])
                            && (-2_079_000.0..=-2_034_000.0).contains(&start[1]) =>
                    {
                        if e.common.handle == 0xCA98 {
                            ca98_grid_lines += 1;
                        } else if (end[0] - start[0]).hypot(end[1] - start[1]) > 50.0 {
                            ca98_sym_lines += 1;
                        }
                    }
                    CadEntityKind::Text { raw_text, .. }
                        if e.common.handle == 0xCA98 && raw_text.contains("ATTDEF") =>
                    {
                        ca98_style_leaks += 1;
                    }
                    _ => {}
                }
            }
        }
        assert!(
            ca98_grid_lines >= 50,
            "[{ext}] expected >=50 grid lines on 0xCA98 (4 outer + 41 horiz + 6 vert), got {ca98_grid_lines}"
        );
        assert!(
            ca98_sym_lines >= 100,
            "[{ext}] expected >=100 upscaled (>50 mm) legend symbol lines in 0xCA98, got {ca98_sym_lines}"
        );
        assert_eq!(
            ca98_style_leaks, 0,
            "[{ext}] expected 0 $TEXTSTYLE$ metadata leaks on 0xCA98"
        );
    }
}

fn make_valid_proxy_polyline_bytes(p0: [f64; 3], p1: [f64; 3]) -> Vec<u8> {
    let mut proxy = Vec::new();
    let total_len: u32 = 8 + 60;
    proxy.extend_from_slice(&total_len.to_le_bytes());
    proxy.extend_from_slice(&1u32.to_le_bytes());
    proxy.extend_from_slice(&60u32.to_le_bytes());
    proxy.extend_from_slice(&6i32.to_le_bytes());
    proxy.extend_from_slice(&2u32.to_le_bytes());
    for c in [p0[0], p0[1], p0[2], p1[0], p1[1], p1[2]] {
        proxy.extend_from_slice(&c.to_le_bytes());
    }
    proxy
}

#[test]
fn wave2_r2_equipment_and_valve_meter_unit_scaling_and_proxy_fallback() {
    let mut doc = CadDocument::new("DWG");
    doc.block_handle_names
        .insert(0x3001, "INLET_SYM".to_string());
    doc.block_handle_names
        .insert(0x3002, "VALVE_SYM".to_string());

    // 1. Meter-unit Equipment (`unit_scale = 0.5 < 5.0`) scales Insert to 0.001 so parent
    //    1000x meter-to-mm block insert yields true 1:1 mm dimensions instead of 500 m blocks.
    let mut w_eq_m = BitWriter::new(23, "ANSI_1252");
    w_eq_m.write_basic_header(0.5);
    w_eq_m.write_rc(1);
    w_eq_m.write_rc(1);
    w_eq_m.write_rc(1); // mode 1
    for b in [1u8, 0, 1, 0, 0] {
        w_eq_m.write_rc(b);
    }
    w_eq_m.write_bd(0.0);
    w_eq_m.write_3bd([-20.4, 34.6, 0.0]);
    w_eq_m.write_3bd([1.0, 0.0, 0.0]);
    w_eq_m.push_handle(0);
    w_eq_m.push_handle(0x3001);
    let out_eq_m = expand_custom_entity(&wrap_custom(w_eq_m.finish(AecClassKind::Equipment)), &doc);
    assert!(matches!(
        &out_eq_m.entities[0].kind,
        CadEntityKind::Insert { block_name, scale, .. }
            if block_name == "INLET_SYM"
                && (scale[0] - 0.001).abs() < 1e-9
                && (scale[1] - 0.001).abs() < 1e-9
    ));

    // 2. Meter-unit PipeValve (`unit_scale = 1.0 < 5.0`) also scales linked block Insert to 0.001.
    let mut w_pv_m = BitWriter::new(23, "ANSI_1252");
    w_pv_m.write_basic_header(1.0);
    w_pv_m.write_rc(1);
    w_pv_m.write_rc(0);
    w_pv_m.write_3bd([12.0, 4.0, 0.0]);
    w_pv_m.write_3bd([0.0, 1.0, 0.0]);
    w_pv_m.push_handle(0);
    w_pv_m.write_rc(1);
    w_pv_m.push_handle(0x3002);
    w_pv_m.push_handle(0);
    w_pv_m.write_string("");
    w_pv_m.write_bd(0.3);
    w_pv_m.write_bd(0.2);
    let out_pv_m = expand_custom_entity(&wrap_custom(w_pv_m.finish(AecClassKind::PipeValve)), &doc);
    assert!(matches!(
        &out_pv_m.entities[0].kind,
        CadEntityKind::Insert { block_name, scale, .. }
            if block_name == "VALVE_SYM" && (scale[0] - 0.001).abs() < 1e-9
    ));

    // 3. Validated proxy graphics are preferred for PipeFitting, and used before synthetic
    //    fallbacks for PipeValve and Equipment when no linked symbol block is resolved.
    let valid_proxy = make_valid_proxy_polyline_bytes([100.0, 200.0, 0.0], [350.0, 200.0, 0.0]);

    let mut pf_custom = {
        let mut w = BitWriter::new(23, "ANSI_1252");
        w.write_basic_header(100.0);
        for b in [1u8, 0, 1, 1, 6, 1, 0, 0] {
            w.write_rc(b);
        }
        w.write_bd(0.0);
        w.write_3bd([100.0, 200.0, 0.0]);
        w.finish(AecClassKind::PipeFitting)
    };
    pf_custom.proxy_graphics = valid_proxy.clone();
    let out_pf = expand_custom_entity(&wrap_custom(pf_custom), &doc);
    assert!(
        out_pf.used_proxy_fallback,
        "PipeFitting should use validated proxy graphics first"
    );
    assert!(
        matches!(
            &out_pf.entities[0].kind,
            CadEntityKind::Line { start, end }
                if (start[0] - 100.0).abs() < 1e-6 && (end[0] - 350.0).abs() < 1e-6
        ) || matches!(
            &out_pf.entities[0].kind,
            CadEntityKind::LwPolyline { vertices, .. } if vertices.len() == 2
        ),
        "expected decoded proxy polyline/line, got {:?}",
        out_pf.entities
    );

    let mut pv_custom = {
        let mut w = BitWriter::new(23, "ANSI_1252");
        w.write_basic_header(100.0);
        w.write_rc(1);
        w.write_rc(0);
        w.write_3bd([100.0, 200.0, 0.0]);
        w.write_3bd([1.0, 0.0, 0.0]);
        w.push_handle(0);
        w.write_rc(1);
        w.push_handle(0);
        w.push_handle(0);
        w.write_string("");
        w.write_bd(200.0);
        w.write_bd(100.0);
        w.finish(AecClassKind::PipeValve)
    };
    pv_custom.proxy_graphics = valid_proxy.clone();
    let out_pv_proxy = expand_custom_entity(&wrap_custom(pv_custom), &doc);
    assert!(
        out_pv_proxy.used_proxy_fallback,
        "PipeValve without linked block should use validated proxy graphics before bowtie fallback"
    );

    let mut eq_custom = {
        let mut w = BitWriter::new(23, "ANSI_1252");
        w.write_basic_header(100.0);
        w.write_rc(1);
        w.write_rc(1);
        w.write_rc(1);
        for b in [1u8, 0, 1, 0, 0] {
            w.write_rc(b);
        }
        w.write_bd(0.0);
        w.write_3bd([100.0, 200.0, 0.0]);
        w.write_3bd([1.0, 0.0, 0.0]);
        w.finish(AecClassKind::Equipment)
    };
    eq_custom.proxy_graphics = valid_proxy;
    let out_eq_proxy = expand_custom_entity(&wrap_custom(eq_custom), &doc);
    assert!(
        out_eq_proxy.used_proxy_fallback,
        "Equipment without linked block should use validated proxy graphics before circle fallback"
    );
}

#[test]
fn wave2_r2_stair_v2_wire_order_u8_steps_and_bounds() {
    let doc = CadDocument::new("DWG");

    // 1. LineStair v2 wire order: (flight_w, run_len, origin, rot_angle), steps clamped to 60,
    //    flight oriented along rotated +Y.
    let mut w_ls = BitWriter::new(23, "ANSI_1252");
    w_ls.write_basic_header(100.0);
    w_ls.write_rc(2); // AecStairHeader ver=2
    w_ls.write_bs(0);
    w_ls.write_bd(3000.0);
    w_ls.write_rc(114); // exceeds cap -> must clamp to 60
    w_ls.write_bd(10.0); // sub-100 tread -> clamps to 100
    w_ls.write_bd(900.0);
    w_ls.write_rc(2); // LineStair ver=2
    w_ls.write_bd(280.0); // flight_w -> clamps to 300
    w_ls.write_bd(2000.0); // run_len
    w_ls.write_3bd([6_820_528.0, -1_934_899.0, 0.0]);
    w_ls.write_bd(-std::f64::consts::FRAC_PI_2); // rotated +Y points along +X
    let out_ls = expand_custom_entity(&wrap_custom(w_ls.finish(AecClassKind::LineStair)), &doc);
    assert_eq!(
        out_ls.entities.len(),
        64,
        "60+1 treads + 2 rails + 1 centerline"
    );
    let (mut x0, mut y0, mut x1, mut y1) = (1e18f64, 1e18f64, -1e18f64, -1e18f64);
    for e in &out_ls.entities {
        if let CadEntityKind::Line { start, end } = e.kind {
            for p in [start, end] {
                x0 = x0.min(p[0]);
                y0 = y0.min(p[1]);
                x1 = x1.max(p[0]);
                y1 = y1.max(p[1]);
            }
        }
    }
    assert!((x0 - 6_820_528.0).abs() < 1.0 && ((x1 - x0) - 6000.0).abs() < 1.0);
    assert!(((y1 - y0) - 300.0).abs() < 1.0);

    // 2. RectStair ver>=2 reads u8 (RC) steps1/steps2 instead of u16 (BS) so compact stairs
    //    never runaway to 512 treads (133 m bars).
    let mut w_rs = BitWriter::new(23, "ANSI_1252");
    w_rs.write_basic_header(100.0);
    // AecPolyPathHeader (ver=1)
    w_rs.write_rc(1);
    w_rs.push_handle(0);
    // RectStair ver=4
    w_rs.write_rc(4);
    w_rs.write_3bd([50_000.0, 20_000.0, 0.0]);
    w_rs.write_bd(0.0);
    w_rs.write_bd(3000.0);
    w_rs.write_bd(260.0);
    w_rs.write_bd(1200.0);
    w_rs.write_bd(100.0);
    w_rs.write_rc(8); // steps1 (u8)
    w_rs.write_rc(8); // steps2 (u8)
    let out_rs = expand_custom_entity(&wrap_custom(w_rs.finish(AecClassKind::RectStair)), &doc);
    let (mut rx0, mut rx1) = (1e18f64, -1e18f64);
    for e in &out_rs.entities {
        if let CadEntityKind::Line { start, end } = e.kind {
            rx0 = rx0.min(start[0]).min(end[0]);
            rx1 = rx1.max(start[0]).max(end[0]);
        }
    }
    assert!(
        ((rx1 - rx0) - 2080.0).abs() < 1.0,
        "RectStair v4 u8 steps must yield 8*260 = 2080 mm run, got {}",
        rx1 - rx0
    );
}

#[test]
fn wave2_r3_sheet_metre_scale_preserves_sub_unit_text_and_cell_padding() {
    use xcad_dwg_sandbox::ir::CadBlock;

    let mut doc = CadDocument::new("dwg");
    // Embedded symbol block (10x10 units + height=2.5 text) to be fit inside a 1.0x0.7 m cell
    doc.blocks.insert(
        "MetreSym".to_string(),
        CadBlock {
            name: "MetreSym".to_string(),
            base_pt: [0.0, 0.0, 0.0],
            entities: vec![
                CadEntity {
                    common: CadEntityCommon::default(),
                    kind: CadEntityKind::Line {
                        start: [0.0, 0.0, 0.0],
                        end: [10.0, 10.0, 0.0],
                    },
                },
                CadEntity {
                    common: CadEntityCommon::default(),
                    kind: CadEntityKind::Text {
                        ins_pt: [5.0, 5.0, 0.0],
                        align_pt: [5.0, 5.0],
                        height: 2.5,
                        rotation_rad: 0.0,
                        width_factor: 0.7,
                        oblique_rad: 0.0,
                        horiz_align: 1,
                        vert_align: 2,
                        style: "Standard".to_string(),
                        raw_text: "$TAG$".to_string(),
                    },
                },
            ],
        },
    );

    // Metre drawing @ 1:100 -> paper_scale = 0.1 (10 mm paper = 1.0 m, 7 mm = 0.7 m, 3.5 mm label = 0.35 m)
    let mut w = BitWriter::new(23, "ANSI_1252");
    w.write_basic_header(0.1);
    w.write_rc(4); // sheet_ver = 4
    w.write_rc(1); // default CellAttr ver=1
    w.write_rc(0); // mask=0 -> default 3.5 mm paper text height
    for _ in 0..3 {
        w.write_rc(1);
        w.write_rc(2); // hidden grid borders to inspect cell contents directly
    }
    // TitleHeader (show=0)
    w.write_rc(1);
    w.write_rc(1);
    w.write_rc(2);
    w.write_rc(0);
    w.write_bd(7.0);
    w.write_rc(0);
    w.write_rc(1);
    w.write_bs(0);
    w.write_rc(1);
    w.write_rc(0);
    w.write_string("");
    w.write_rc(1);
    w.write_rc(0);
    // 2 cols: each 10.0 paper mm -> 1.0 drawing unit wide
    w.write_bs(2);
    for _ in 0..2 {
        w.write_rc(1);
        w.write_rc(1);
        w.write_rc(0);
        w.write_rc(1);
        w.write_rc(2);
        w.write_rc(0);
        w.write_bd(10.0);
    }
    // 1 row: 7.0 paper mm -> 0.7 drawing unit high
    w.write_bs(1);
    w.write_rc(1);
    w.write_rc(1);
    w.write_rc(2);
    w.write_rc(0);
    w.write_bd(7.0);
    w.write_rc(0);
    // n_merged = 0
    w.write_bs(0);
    // Cell (0, 0): plain text label -> height MUST be 3.5 * 0.1 = 0.35 (NOT clamped to 1.0)
    w.write_rc(1);
    w.write_bs(0);
    w.write_rc(1);
    w.write_rc(0);
    w.write_string("M-100");
    // Cell (0, 1): embedded symbol block fit into [1.0..2.0, 0.0..0.7] with 8% pad = 0.056
    w.write_rc(1);
    w.write_bs(0);
    w.write_rc(1);
    w.write_rc(0);
    w.write_string("^B{BLOCK=MetreSym;FLAG=0}{$TAG$=S1}");
    w.write_bd(7.0);
    w.write_rc(7); // BottomLeft
    w.write_3bd([0.0, 0.0, 0.0]);
    w.write_bd(0.0);
    w.write_rc(0);

    let out = expand_custom_entity(&wrap_custom(w.finish(AecClassKind::Sheet)), &doc);
    let label_h = out
        .entities
        .iter()
        .find_map(|e| match &e.kind {
            CadEntityKind::Text {
                raw_text, height, ..
            } if raw_text == "M-100" => Some(*height),
            _ => None,
        })
        .expect("expected plain cell text M-100");
    assert!(
        (label_h - 0.35).abs() < 1e-6,
        "metre-scale 3.5 mm paper label must scale to 0.35 drawing units, got {label_h}"
    );

    let sym_h = out
        .entities
        .iter()
        .find_map(|e| match &e.kind {
            CadEntityKind::Text {
                raw_text, height, ..
            } if raw_text == "S1" => Some(*height),
            _ => None,
        })
        .expect("expected embedded block text S1");
    // inner_h = 0.7 - 2*(0.7*0.08) = 0.588 -> fit_scale = 0.0588 -> sym text height = 2.5*0.0588 = 0.147
    assert!(
        (sym_h - 0.147).abs() < 1e-3,
        "embedded symbol text height must scale proportionally (~0.147), not clamp to 1.0, got {sym_h}"
    );

    let sym_line = out
        .entities
        .iter()
        .find_map(|e| match e.kind {
            CadEntityKind::Line { start, end } => Some((start, end)),
            _ => None,
        })
        .expect("expected embedded symbol diagonal line");
    assert!(
        sym_line.0[0] >= 1.0
            && sym_line.1[0] <= 2.0
            && sym_line.0[1] >= 0.0
            && sym_line.1[1] <= 0.7,
        "embedded symbol must fit strictly inside sub-unit cell [1..2, 0..0.7], got {:?}",
        sym_line
    );
}

#[test]
fn wave2_r4_double_line_pipe_uses_native_nom_dia_when_outer_zero() {
    let doc = CadDocument::new("DWG");

    let build_dl_pipe = |nom_dia: f64, outer_dia: f64| {
        let mut w = BitWriter::new(23, "ANSI_1252");
        w.write_basic_header(100.0); // no PIPE_OUTER_DN in property map
                                     // PipePrototype ver=1
        w.write_rc(1);
        w.write_rc(0);
        w.write_rc(0);
        w.write_rc(0);
        w.write_3bd([0.0, 0.0, 2500.0]);
        w.write_3bd([2000.0, 0.0, 2500.0]);
        w.write_bd(0.0);
        w.write_string("W");
        w.push_handle(0);
        w.write_rc(0);
        w.push_handle(0);
        w.write_rc(0);
        w.write_rc(0); // n1
        w.write_rc(0);
        w.write_rc(0); // n2
        w.push_handle(0);
        w.push_handle(0);
        w.write_bd(0.0);
        w.write_3bd([0.0, 0.0, 1.0]);
        w.write_bit(0);
        // Pipe ver=2 (<3)
        w.write_rc(2);
        w.write_bd(nom_dia);
        w.write_bd(0.0);
        w.write_bd(2500.0);
        w.write_bd(2500.0);
        w.write_bs(0);
        w.write_string("DN300");
        w.write_bd(0.5);
        w.write_bd(100.0);
        // DoubleLinePipe ver=2 (<3)
        w.write_rc(2);
        w.write_bd(outer_dia);
        w.write_bd(6.0);
        w.write_bs(0);
        w.finish(AecClassKind::DoubleLinePipe)
    };

    // 1. No PIPE_OUTER_DN + native DN300 + outer_dia 0 -> width MUST be 300 (y = +/-150)
    let out_zero_outer = expand_custom_entity(&wrap_custom(build_dl_pipe(300.0, 0.0)), &doc);
    let mut y_vals: Vec<f64> = out_zero_outer
        .entities
        .iter()
        .filter_map(|e| match e.kind {
            CadEntityKind::Line { start, end } if (start[1] - end[1]).abs() < 1e-6 => {
                Some(start[1])
            }
            _ => None,
        })
        .collect();
    y_vals.sort_by(|a, b| a.total_cmp(b));
    let span = y_vals.last().copied().unwrap_or(0.0) - y_vals.first().copied().unwrap_or(0.0);
    assert!(
        (span - 300.0).abs() < 1.0,
        "DoubleLinePipe with native DN300 and outer=0 must preserve 300 mm rail spacing, got {span}"
    );

    // 2. Explicit valid outer_dia (325.0) overrides native nom_dia (300.0)
    let out_explicit_outer = expand_custom_entity(&wrap_custom(build_dl_pipe(300.0, 325.0)), &doc);
    let mut y_vals2: Vec<f64> = out_explicit_outer
        .entities
        .iter()
        .filter_map(|e| match e.kind {
            CadEntityKind::Line { start, end } if (start[1] - end[1]).abs() < 1e-6 => {
                Some(start[1])
            }
            _ => None,
        })
        .collect();
    y_vals2.sort_by(|a, b| a.total_cmp(b));
    let span2 = y_vals2.last().copied().unwrap_or(0.0) - y_vals2.first().copied().unwrap_or(0.0);
    assert!(
        (span2 - 325.0).abs() < 1.0,
        "DoubleLinePipe with explicit outer=325 must override DN300, got {span2}"
    );
}

#[test]
fn wave2_r4_sheet_quarter_arc_and_elliptical_arc_tight_bbox() {
    use std::f64::consts::FRAC_PI_2;
    use xcad_dwg_sandbox::ir::CadBlock;

    let mut doc = CadDocument::new("dwg");
    // Quarter circular arc [0, PI/2] with r=100 -> exact bbox [0..100, 0..100] (NOT [-100..100])
    doc.blocks.insert(
        "QuarterArcSym".to_string(),
        CadBlock {
            name: "QuarterArcSym".to_string(),
            base_pt: [0.0, 0.0, 0.0],
            entities: vec![CadEntity {
                common: CadEntityCommon::default(),
                kind: CadEntityKind::Arc {
                    center: [0.0, 0.0, 0.0],
                    radius: 100.0,
                    start_angle_rad: 0.0,
                    end_angle_rad: FRAC_PI_2,
                },
            }],
        },
    );
    // Quarter elliptical arc [0, PI/2] with a=100, b=50 -> exact bbox [0..100, 0..50]
    doc.blocks.insert(
        "QuarterEllipseSym".to_string(),
        CadBlock {
            name: "QuarterEllipseSym".to_string(),
            base_pt: [0.0, 0.0, 0.0],
            entities: vec![CadEntity {
                common: CadEntityCommon::default(),
                kind: CadEntityKind::Ellipse {
                    center: [0.0, 0.0, 0.0],
                    major_axis: [100.0, 0.0, 0.0],
                    axis_ratio: 0.5,
                    start_param: 0.0,
                    end_param: FRAC_PI_2,
                },
            }],
        },
    );

    let mut w = BitWriter::new(23, "ANSI_1252");
    w.write_basic_header(1.0);
    w.write_rc(4); // sheet_ver = 4
    w.write_rc(1);
    w.write_rc(0);
    for _ in 0..3 {
        w.write_rc(1);
        w.write_rc(2); // hidden grid
    }
    // TitleHeader (show=0)
    w.write_rc(1);
    w.write_rc(1);
    w.write_rc(2);
    w.write_rc(0);
    w.write_bd(100.0);
    w.write_rc(0);
    w.write_rc(1);
    w.write_bs(0);
    w.write_rc(1);
    w.write_rc(0);
    w.write_string("");
    w.write_rc(1);
    w.write_rc(0);
    // 2 cols x 1 row of 100x100 cells (8% pad = 8 -> inner 84x84)
    w.write_bs(2);
    for _ in 0..2 {
        w.write_rc(1);
        w.write_rc(1);
        w.write_rc(0);
        w.write_rc(1);
        w.write_rc(2);
        w.write_rc(0);
        w.write_bd(100.0);
    }
    w.write_bs(1);
    w.write_rc(1);
    w.write_rc(1);
    w.write_rc(2);
    w.write_rc(0);
    w.write_bd(100.0);
    w.write_rc(0);
    w.write_bs(0); // n_merged = 0
    for blk_name in ["QuarterArcSym", "QuarterEllipseSym"] {
        w.write_rc(1);
        w.write_bs(0);
        w.write_rc(1);
        w.write_rc(0);
        w.write_string(&format!("^B{{BLOCK={blk_name};FLAG=0}}"));
    }
    w.write_bd(100.0);
    w.write_rc(7);
    w.write_3bd([0.0, 0.0, 0.0]);
    w.write_bd(0.0);
    w.write_rc(0);

    let out = expand_custom_entity(&wrap_custom(w.finish(AecClassKind::Sheet)), &doc);
    let (arc_c, arc_r) = out
        .entities
        .iter()
        .find_map(|e| match e.kind {
            CadEntityKind::Arc { center, radius, .. } => Some((center, radius)),
            _ => None,
        })
        .expect("expected expanded QuarterArcSym Arc");
    // Exact bbox [0..100, 0..100] -> uniform_scale = 84/100 = 0.84 -> radius = 84.0 (NOT 42.0),
    // and center maps to (50 - 50*0.84, 50 - 50*0.84) = (8.0, 8.0) so arc fills [8..92, 8..92].
    assert!(
        (arc_r - 84.0).abs() < 1e-6,
        "quarter Arc must fit to radius 84.0 (not 42.0 full-circle bound), got {arc_r}"
    );
    assert!(
        (arc_c[0] - 8.0).abs() < 1e-6 && (arc_c[1] - 8.0).abs() < 1e-6,
        "quarter Arc must be centered in cell with origin at (8, 8), got {:?}",
        arc_c
    );

    let (el_c, el_maj) = out
        .entities
        .iter()
        .find_map(|e| match e.kind {
            CadEntityKind::Ellipse {
                center, major_axis, ..
            } => Some((center, major_axis)),
            _ => None,
        })
        .expect("expected expanded QuarterEllipseSym Ellipse");
    // Exact bbox [0..100, 0..50] -> uniform_scale = min(84/100, 84/50) = 0.84 -> major_len = 84.0,
    // centered in cell [100..200, 0..100] -> center = (150 - 50*0.84, 50 - 25*0.84) = (108.0, 29.0).
    let maj_len = el_maj[0].hypot(el_maj[1]);
    assert!(
        (maj_len - 84.0).abs() < 1e-6,
        "quarter Ellipse must fit to major_len 84.0 (not 42.0), got {maj_len}"
    );
    assert!(
        (el_c[0] - 108.0).abs() < 1e-6 && (el_c[1] - 29.0).abs() < 1e-6,
        "quarter Ellipse must be centered in cell [100..200, 0..100] at (108, 29), got {:?}",
        el_c
    );
}

#[test]
fn wave2_r4_sheet_v6_row_col_mode2_grid_flag27_upscale_and_textstyle_filter() {
    use xcad_dwg_sandbox::ir::CadBlock;

    let mut doc = CadDocument::new("dwg");
    // Normalized ~1.3x0.65 equipment symbol block (like schedule legend blocks)
    doc.blocks.insert(
        "UnitEquipBox".to_string(),
        CadBlock {
            name: "UnitEquipBox".to_string(),
            base_pt: [0.0, 0.0, 0.0],
            entities: vec![
                CadEntity {
                    common: CadEntityCommon::default(),
                    kind: CadEntityKind::Line {
                        start: [-0.65, 0.0, 0.0],
                        end: [0.65, 0.0, 0.0],
                    },
                },
                CadEntity {
                    common: CadEntityCommon::default(),
                    kind: CadEntityKind::Line {
                        start: [-0.65, 0.65, 0.0],
                        end: [0.65, 0.65, 0.0],
                    },
                },
                CadEntity {
                    common: CadEntityCommon::default(),
                    kind: CadEntityKind::Line {
                        start: [-0.65, 0.0, 0.0],
                        end: [-0.65, 0.65, 0.0],
                    },
                },
                CadEntity {
                    common: CadEntityCommon::default(),
                    kind: CadEntityKind::Line {
                        start: [0.65, 0.0, 0.0],
                        end: [0.65, 0.65, 0.0],
                    },
                },
            ],
        },
    );

    // 2x2 table at scale=150: table-level styles are mode=1 (visible), while per-row and per-col
    // styles are mode=2 ("inherit table inner style"). Must emit ALL inner horizontal + vertical lines!
    let mut w = BitWriter::new(23, "ANSI_1252");
    w.write_basic_header(150.0);
    w.write_rc(4); // sheet_ver = 4
    w.write_rc(1); // default CellAttr
    w.write_rc(0);
    // outer, inner_h, inner_v LineStyle: ver=1, mode=1 (visible) with default color/width
    for _ in 0..3 {
        w.write_rc(1);
        w.write_rc(1);
        w.write_bs(0);
        w.push_handle(0);
        w.write_bd(0.0);
    }
    // TitleHeader (show=0)
    w.write_rc(1);
    w.write_rc(1);
    w.write_rc(2);
    w.write_rc(0);
    w.write_bd(7.0);
    w.write_rc(0);
    w.write_rc(1);
    w.write_bs(0);
    w.write_rc(1);
    w.write_rc(0);
    w.write_string("");
    w.write_rc(1);
    w.write_rc(0);
    // 2 cols (each 12 paper mm -> 1800 mm), per-col LineStyle mode=2 (inherit inner_v)
    w.write_bs(2);
    for _ in 0..2 {
        w.write_rc(1);
        w.write_rc(1);
        w.write_rc(0);
        w.write_rc(1);
        w.write_rc(2);
        w.write_rc(0);
        w.write_bd(12.0);
    }
    // 2 rows (each 7 paper mm -> 1050 mm), per-row LineStyle mode=2 (inherit inner_h)
    w.write_bs(2);
    for _ in 0..2 {
        w.write_rc(1);
        w.write_rc(1);
        w.write_rc(2);
        w.write_rc(0);
        w.write_bd(7.0);
        w.write_rc(0);
    }
    w.write_bs(0); // n_merged = 0
                   // Cell (0,0): FLAG=27 with ONLY $TEXTSTYLE$ (no $TEXT$) -> must upscale symbol box AND NOT emit "_TEL_ATTDEF"
                   // Cell (0,1): FLAG=27 with $TEXT$=QT and $TEXTSTYLE$ -> must upscale symbol box AND emit "QT"
                   // Cells (1,0), (1,1): plain labels
    for txt in [
        "^B{BLOCK=UnitEquipBox;FLAG=27;}{$TEXTSTYLE$=_TEL_ATTDEF;}",
        "^B{BLOCK=UnitEquipBox;FLAG=27;}{$TEXT$=QT;$TEXTSTYLE$=_TEL_ATTDEF;}",
        "1",
        "2",
    ] {
        w.write_rc(1);
        w.write_bs(0);
        w.write_rc(1);
        w.write_rc(0);
        w.write_string(txt);
    }
    w.write_bd(7.0);
    w.write_rc(7); // BottomLeft
    w.write_3bd([0.0, 0.0, 0.0]);
    w.write_bd(0.0);
    w.write_rc(0);

    let out = expand_custom_entity(&wrap_custom(w.finish(AecClassKind::Sheet)), &doc);
    // 1. Inner horizontal line at y=1050 (x: 0..3600) and inner vertical line at x=1800 (y: 0..2100) MUST exist
    let has_inner_h = out.entities.iter().any(|e| {
        matches!(
            e.kind,
            CadEntityKind::Line { start, end }
                if (start[1] - 1050.0).abs() < 1e-3
                    && (end[1] - 1050.0).abs() < 1e-3
                    && (end[0] - start[0]).abs() > 3500.0
        )
    });
    let has_inner_v = out.entities.iter().any(|e| {
        matches!(
            e.kind,
            CadEntityKind::Line { start, end }
                if (start[0] - 1800.0).abs() < 1e-3
                    && (end[0] - 1800.0).abs() < 1e-3
                    && (end[1] - start[1]).abs() > 2000.0
        )
    });
    assert!(
        has_inner_h,
        "per-row mode=2 must inherit visible inner_horiz_style"
    );
    assert!(
        has_inner_v,
        "per-col mode=2 must inherit visible inner_vert_style"
    );

    // 2. FLAG=27 symbol box (1.3x0.65) in 1800x1050 cell must upscale to ~1512x756 (NOT 1.3x0.65!)
    let max_sym_line = out
        .entities
        .iter()
        .filter_map(|e| match e.kind {
            CadEntityKind::Line { start, end }
                if start[0] > 10.0 && end[0] < 1790.0 && start[1] > 10.0 && end[1] < 1040.0 =>
            {
                Some((end[0] - start[0]).hypot(end[1] - start[1]))
            }
            _ => None,
        })
        .fold(0.0f64, f64::max);
    assert!(
        max_sym_line > 1000.0,
        "FLAG=27 normalized symbol block must upscale to fill cell (>1000 mm), got {max_sym_line}"
    );

    // 3. $TEXTSTYLE$ metadata must NEVER leak as display text, while $TEXT$=QT must be emitted
    let texts: Vec<&str> = out
        .entities
        .iter()
        .filter_map(|e| match &e.kind {
            CadEntityKind::Text { raw_text, .. } => Some(raw_text.as_str()),
            _ => None,
        })
        .collect();
    assert!(
        !texts.iter().any(|t| t.contains("ATTDEF")),
        "$TEXTSTYLE$ metadata must never be emitted as text: {texts:?}"
    );
    assert!(
        texts.contains(&"QT"),
        "expected $TEXT$ override QT in {texts:?}"
    );
}

#[test]
fn wave2_r5_sheet_text_byte_budget_caps_cloned_block_text_dos() {
    use xcad_dwg_sandbox::ir::CadBlock;

    let mut doc = CadDocument::new("dwg");
    // 64 KiB MText cloned across 100 cells = 6.4 MiB > 4 MiB cumulative text-byte budget.
    let big_payload = "A".repeat(64 * 1024);
    doc.blocks.insert(
        "HeavyTextSym".to_string(),
        CadBlock {
            name: "HeavyTextSym".to_string(),
            base_pt: [0.0, 0.0, 0.0],
            entities: vec![
                CadEntity {
                    common: CadEntityCommon::default(),
                    kind: CadEntityKind::Line {
                        start: [0.0, 0.0, 0.0],
                        end: [10.0, 10.0, 0.0],
                    },
                },
                CadEntity {
                    common: CadEntityCommon::default(),
                    kind: CadEntityKind::MText {
                        ins_pt: [5.0, 5.0, 0.0],
                        x_axis_dir: [1.0, 0.0, 0.0],
                        height: 2.5,
                        rect_width: 10.0,
                        attachment: 5,
                        style: "Standard".to_string(),
                        raw_text: big_payload,
                    },
                },
            ],
        },
    );

    let n_cols: u16 = 10;
    let n_rows: u16 = 10;
    let mut w = BitWriter::new(23, "ANSI_1252");
    w.write_basic_header(1.0);
    w.write_rc(4);
    w.write_rc(1);
    w.write_rc(0);
    for _ in 0..3 {
        w.write_rc(1);
        w.write_rc(2);
    }
    // TitleHeader (show=0)
    w.write_rc(1);
    w.write_rc(1);
    w.write_rc(2);
    w.write_rc(0);
    w.write_bd(10.0);
    w.write_rc(0);
    w.write_rc(1);
    w.write_bs(0);
    w.write_rc(1);
    w.write_rc(0);
    w.write_string("");
    w.write_rc(1);
    w.write_rc(0);
    w.write_bs(n_cols);
    for _ in 0..n_cols {
        w.write_rc(1);
        w.write_rc(1);
        w.write_rc(0);
        w.write_rc(1);
        w.write_rc(2);
        w.write_rc(0);
        w.write_bd(20.0);
    }
    w.write_bs(n_rows);
    for _ in 0..n_rows {
        w.write_rc(1);
        w.write_rc(1);
        w.write_rc(2);
        w.write_rc(0);
        w.write_bd(20.0);
        w.write_rc(0);
    }
    w.write_bs(0);
    for _ in 0..(usize::from(n_cols) * usize::from(n_rows)) {
        w.write_rc(1);
        w.write_bs(0);
        w.write_rc(1);
        w.write_rc(0);
        w.write_string("^B{BLOCK=HeavyTextSym;FLAG=0}");
    }
    w.write_bd(20.0);
    w.write_rc(7);
    w.write_3bd([0.0, 0.0, 0.0]);
    w.write_bd(0.0);
    w.write_rc(0);

    let out = expand_custom_entity(&wrap_custom(w.finish(AecClassKind::Sheet)), &doc);
    assert!(
        out.entities.is_empty(),
        "Sheet expanding >4 MiB of cloned block text must be rejected by text-byte budget, got {} ents",
        out.entities.len()
    );
}

#[test]
fn wave2_r5_polycurve_3d_preserves_curved_level_landing_and_sloped_lines() {
    let doc = CadDocument::new("DWG");

    // Sloped stair handrail run [0,0,0] -> [2000,0,1200] (straight) followed by
    // a curved level landing [2000,0,1200] -> [2000,1500,1200] (bulge = 0.5).
    let mut w = BitWriter::new(23, "ANSI_1252");
    w.write_basic_header(100.0);
    w.write_rc(2); // hr_ver
    w.write_rc(1); // style_flag
    w.write_rc(1); // post_flag
    w.write_rc(0); // path_ver
    w.write_bl(3); // 3 vertices
    w.write_3bd([0.0, 0.0, 0.0]);
    w.write_bd(0.0); // straight sloped segment
    w.write_3bd([2000.0, 0.0, 1200.0]);
    w.write_bd(0.5); // curved level landing
    w.write_3bd([2000.0, 1500.0, 1200.0]);
    w.write_bd(0.0);
    w.write_bit(0); // open

    let out = expand_custom_entity(&wrap_custom(w.finish(AecClassKind::Handrail)), &doc);
    assert_eq!(
        out.entities.len(),
        2,
        "expected 1 sloped 3D Line + 1 curved level LwPolyline"
    );
    assert!(
        matches!(
            out.entities[0].kind,
            CadEntityKind::Line { start, end }
                if (start[2] - 0.0).abs() < 1e-6 && (end[2] - 1200.0).abs() < 1e-6
        ),
        "sloped segment must remain 3D Line preserving per-vertex Z, got {:?}",
        out.entities[0].kind
    );
    assert!(
        matches!(
            &out.entities[1].kind,
            CadEntityKind::LwPolyline {
                closed: false,
                elevation,
                vertices,
                ..
            } if (*elevation - 1200.0).abs() < 1e-6
                && vertices.len() == 2
                && (vertices[0].bulge - 0.5).abs() < 1e-6
        ),
        "curved level landing must preserve arc bulge in LwPolyline at z=1200, got {:?}",
        out.entities[1].kind
    );
}

#[test]
fn wave3_r08_multileader_ignores_sentinel_tail_and_uses_header_arrow_type() {
    let mut doc = CadDocument::new("dwg");
    doc.styles.push(CadTextStyle {
        name: "LeaderStyle".to_string(),
        font_file: "xcad-simplex.shx".to_string(),
        bigfont_file: String::new(),
        width_factor: 0.85,
        oblique_rad: 0.0,
    });
    doc.style_handle_names
        .insert(0x801, "LeaderStyle".to_string());

    // 1. ml_ver = 3 with real arrow_type = 1 (circle) BEFORE top_str,
    //    and trailing (3.0, -1000.0, 3u8) sentinel tail after target_pts.
    let mut w = BitWriter::new(23, "ANSI_1252");
    w.write_basic_header(150.0);
    w.write_rc(1); // SymbWithText ver=1
    w.push_handle(0x801);
    w.write_bd(3.5); // text_h = 525.0
    w.write_rc(3); // ml_ver = 3
    w.write_rc(0); // flags
    w.write_2rd([6_525_000.0, -1_975_000.0]); // shelf_pt
    w.write_bd(40.0); // shelf_len_paper -> 6000 mm
    w.write_rc(1); // real arrow_type = 1 (dot/circle)
    w.write_string("FLOW-PATH");
    w.write_string("NOTE-BELOW");
    w.write_rc(1); // n_pts
    w.write_2rd([6_524_000.0, -1_976_000.0]); // target_pt
    w.write_bd(3.0); // trailing arrow_size_paper (valid in 0.1..=20.0)
    w.write_bd(-1000.0); // sentinel default — MUST NOT be read as text_gap_paper!
    w.write_rc(3); // trailing byte — MUST NOT override arrow_type!

    let out = expand_custom_entity(&wrap_custom(w.finish(AecClassKind::MultiLeader)), &doc);
    assert!(!out.used_proxy_fallback);

    let text_h = 3.5 * 150.0;
    let bot_h = 0.9 * text_h;

    let top = out
        .entities
        .iter()
        .find_map(|e| match &e.kind {
            CadEntityKind::Text {
                ins_pt,
                height,
                width_factor,
                raw_text,
                ..
            } if raw_text == "FLOW-PATH" => Some((*ins_pt, *height, *width_factor)),
            _ => None,
        })
        .expect("expected FLOW-PATH top text");
    assert!(
        (top.0[0] - 6_525_000.0).abs() < 1e-6,
        "top text X must anchor at shelf left without sentinel gap offset, got {}",
        top.0[0]
    );
    assert!(
        (top.0[1] - (-1_975_000.0 + 0.2 * text_h)).abs() < 1e-6,
        "top text Y must sit at shelf_y + 0.2*text_h, got {}",
        top.0[1]
    );
    assert!(
        (top.2 - 0.85).abs() < 1e-6,
        "width_factor must not be crushed to 0.40 by sentinel gap, got {}",
        top.2
    );

    let bot = out
        .entities
        .iter()
        .find_map(|e| match &e.kind {
            CadEntityKind::Text {
                ins_pt,
                height,
                width_factor,
                raw_text,
                ..
            } if raw_text == "NOTE-BELOW" => Some((*ins_pt, *height, *width_factor)),
            _ => None,
        })
        .expect("expected NOTE-BELOW bottom text");
    assert!(
        (bot.0[0] - 6_525_000.0).abs() < 1e-6,
        "bottom text X must anchor at shelf left, got {}",
        bot.0[0]
    );
    assert!(
        (bot.0[1] - (-1_975_000.0 - 1.15 * bot_h)).abs() < 1e-6,
        "bottom text Y must sit at shelf_y - 1.15*bot_h, got {}",
        bot.0[1]
    );
    assert!((bot.1 - bot_h).abs() < 1e-6);
    assert!((bot.2 - 0.85).abs() < 1e-6);

    // Header arrow_type=1 must emit a Circle (not a tick Line from trailing 3u8),
    // with radius = 3.0 * 150.0 * 0.5 = 225.0.
    assert!(
        out.entities.iter().any(|e| matches!(
            &e.kind,
            CadEntityKind::Circle { radius, .. } if (*radius - 225.0).abs() < 1e-6
        )),
        "header arrow_type=1 must emit Circle arrow with radius 225.0: {:?}",
        out.entities
    );

    // 2. Header arrow_type = 0 with trailing (999.0, -1000.0, 1u8) must emit NO arrow Circle/tick.
    let mut w_none = BitWriter::new(23, "ANSI_1252");
    w_none.write_basic_header(100.0);
    w_none.write_rc(1);
    w_none.push_handle(0x801);
    w_none.write_bd(3.5);
    w_none.write_rc(3);
    w_none.write_rc(0);
    w_none.write_2rd([1000.0, 2000.0]);
    w_none.write_bd(30.0);
    w_none.write_rc(0); // header arrow_type = 0 (none)
    w_none.write_string("NO-ARROW");
    w_none.write_string("");
    w_none.write_rc(1);
    w_none.write_2rd([500.0, 1500.0]);
    w_none.write_bd(999.0); // out-of-range arrow size
    w_none.write_bd(-1000.0);
    w_none.write_rc(1); // must NOT be read as arrow_type!
    let out_none =
        expand_custom_entity(&wrap_custom(w_none.finish(AecClassKind::MultiLeader)), &doc);
    assert!(
        !out_none
            .entities
            .iter()
            .any(|e| matches!(e.kind, CadEntityKind::Circle { .. })),
        "header arrow_type=0 must emit no arrow circle even when tail has 1u8"
    );
    let line_count = out_none
        .entities
        .iter()
        .filter(|e| matches!(e.kind, CadEntityKind::Line { .. }))
        .count();
    assert_eq!(
        line_count, 2,
        "header arrow_type=0 must emit only leader + shelf (2 lines)"
    );
}

#[test]
fn wave3_r09_multileader_multiline_unicode_and_continuous_linetype() {
    let doc = CadDocument::new("dwg");

    let mut w = BitWriter::new(23, "ANSI_1252");
    w.write_basic_header(100.0);
    w.write_rc(1);
    w.push_handle(0);
    w.write_bd(3.5); // text_h = 350.0, bot_h = 315.0
    w.write_rc(3); // ml_ver = 3
    w.write_rc(0);
    w.write_2rd([2000.0, 4000.0]);
    w.write_bd(40.0); // shelf_len = 4000.0
    w.write_rc(1); // circle arrow
    w.write_string("TOP-1\\PTOP-2");
    w.write_string("FAN-UNIT\r\nL:250m\\U+00B3/h\r\nP:120Pa\nN:0.06kW");
    w.write_rc(1);
    w.write_2rd([1000.0, 3000.0]);
    w.write_bd(2.0);
    w.write_bd(-1000.0);

    let mut ent = wrap_custom(w.finish(AecClassKind::MultiLeader));
    ent.common.layer = "P-DRAIN".to_string();
    ent.common.linetype = "BYLAYER".to_string();

    let out = expand_custom_entity(&ent, &doc);
    assert!(!out.used_proxy_fallback);

    // All leader lines, shelf line, and arrow circle MUST force Continuous linetype.
    let mut geom_count = 0usize;
    for e in &out.entities {
        if matches!(
            e.kind,
            CadEntityKind::Line { .. } | CadEntityKind::Circle { .. }
        ) {
            geom_count += 1;
            assert_eq!(
                e.common.linetype, "Continuous",
                "MultiLeader geometry must force Continuous linetype, got {:?}",
                e.common.linetype
            );
        }
    }
    assert_eq!(
        geom_count, 3,
        "expected leader line + shelf line + arrow circle"
    );

    let text_h = 350.0;
    let bot_h = 0.9 * text_h;
    let texts: Vec<([f64; 3], f64, &str)> = out
        .entities
        .iter()
        .filter_map(|e| match &e.kind {
            CadEntityKind::Text {
                ins_pt,
                height,
                raw_text,
                ..
            } => Some((*ins_pt, *height, raw_text.as_str())),
            _ => None,
        })
        .collect();

    assert_eq!(
        texts.len(),
        6,
        "expected 2 top lines + 4 bottom lines, got {:?}",
        texts
    );
    // Top lines stacked upward: TOP-1 above TOP-2, TOP-2 sits at shelf_y + 0.2*text_h
    assert_eq!(texts[0].2, "TOP-1");
    assert!(
        (texts[0].0[1] - (4000.0 + 0.2 * text_h + 1.25 * text_h)).abs() < 1e-6,
        "TOP-1 Y mismatch: {}",
        texts[0].0[1]
    );
    assert_eq!(texts[1].2, "TOP-2");
    assert!(
        (texts[1].0[1] - (4000.0 + 0.2 * text_h)).abs() < 1e-6,
        "TOP-2 Y mismatch: {}",
        texts[1].0[1]
    );
    // Bottom lines stacked downward with \U+00B3 decoded to '³'
    let expected_bot = ["FAN-UNIT", "L:250m\u{00B3}/h", "P:120Pa", "N:0.06kW"];
    for (idx, exp) in expected_bot.iter().enumerate() {
        let (pt, h, txt) = texts[2 + idx];
        assert_eq!(txt, *exp, "bottom line {idx} text mismatch");
        assert!((h - bot_h).abs() < 1e-6);
        let exp_y = 4000.0 - 1.15 * bot_h - (idx as f64) * 1.25 * bot_h;
        assert!(
            (pt[1] - exp_y).abs() < 1e-6,
            "bottom line {idx} Y mismatch: got {}, expected {exp_y}",
            pt[1]
        );
    }

    // Line-count cap: 40 lines must be capped to <= 32 lines
    let many_lines = (0..40)
        .map(|i| format!("L{i}"))
        .collect::<Vec<_>>()
        .join("\n");
    let mut w_cap = BitWriter::new(23, "ANSI_1252");
    w_cap.write_basic_header(100.0);
    w_cap.write_rc(1);
    w_cap.push_handle(0);
    w_cap.write_bd(3.5);
    w_cap.write_rc(3);
    w_cap.write_rc(0);
    w_cap.write_2rd([0.0, 0.0]);
    w_cap.write_bd(20.0);
    w_cap.write_rc(2); // tick arrow
    w_cap.write_string(&many_lines);
    w_cap.write_string("");
    w_cap.write_rc(1);
    w_cap.write_2rd([-500.0, -500.0]);
    let out_cap = expand_custom_entity(&wrap_custom(w_cap.finish(AecClassKind::MultiLeader)), &doc);
    let emitted_texts = out_cap
        .entities
        .iter()
        .filter(|e| matches!(e.kind, CadEntityKind::Text { .. }))
        .count();
    assert_eq!(emitted_texts, 32, "multi-line top_str must cap at 32 lines");
    // Tick arrow line must also be Continuous
    assert!(out_cap
        .entities
        .iter()
        .filter(|e| matches!(e.kind, CadEntityKind::Line { .. }))
        .all(|e| e.common.linetype == "Continuous"));
}

#[test]
fn wave3_r10_elevation_dual_separator_wire_order_world_height_and_continuous() {
    let doc = CadDocument::new("dwg");

    // 1. elev_ver = 2, flags = 0, unit_factor = 1000.0 right after elev_val,
    //    dual elevation "-5.800&218.500", host linetype = DASH.
    let mut w1 = BitWriter::new(23, "ANSI_1252");
    w1.write_basic_header(100.0);
    w1.write_rc(1); // SymbWithText ver=1
    w1.push_handle(0);
    w1.write_bd(3.5); // paper 3.5 -> 350.0 mm
    w1.write_rc(2); // elev_ver = 2
    w1.write_rc(0); // flags = 0
    w1.write_2rd([10_000.0, 20_000.0]); // base_pt
    w1.write_string("-5.800&218.500");
    w1.write_bd(-5.8); // elev_val
    w1.write_bd(1000.0); // unit_factor (MUST NOT be misread as tri_h = 1000 * 100!)

    let mut e1 = wrap_custom(w1.finish(AecClassKind::Elevation));
    e1.common.linetype = "DASH".to_string();
    let out1 = expand_custom_entity(&e1, &doc);
    assert!(!out1.used_proxy_fallback);

    let (txt1, h1) = out1
        .entities
        .iter()
        .find_map(|e| match &e.kind {
            CadEntityKind::Text {
                raw_text, height, ..
            } => Some((raw_text.as_str(), *height)),
            _ => None,
        })
        .expect("expected elevation label");
    assert_eq!(txt1, "-5.800 218.500");
    assert!((h1 - 350.0).abs() < 1e-6);

    // Triangle left vertex at base_pt + (-h, +h) where h = (350 * 0.86) = 301.0 (NOT 100,000!).
    let exp_h = 350.0 * 0.86;
    assert!(
        out1.entities.iter().any(|e| matches!(
            &e.kind,
            CadEntityKind::Line { start, end }
                if (start[0] - 10_000.0).abs() < 1e-6
                    && (start[1] - 20_000.0).abs() < 1e-6
                    && (end[0] - (10_000.0 - exp_h)).abs() < 1e-6
                    && (end[1] - (20_000.0 + exp_h)).abs() < 1e-6
        )),
        "triangle height must be derived from text_h*0.86 = {exp_h}, not unit_factor=1000: {:?}",
        out1.entities
    );
    assert!(
        out1.entities
            .iter()
            .filter(|e| matches!(e.kind, CadEntityKind::Line { .. }))
            .all(|e| e.common.linetype == "Continuous"),
        "Elevation symbol lines must force Continuous linetype"
    );

    // 2. elev_ver = 2 with flags = 4 | 8: unit_factor comes BEFORE leader_len & rot_angle,
    //    symb.text_height = 500.0 (already world units -> stays 500.0), "&=" -> " ".
    let mut w2 = BitWriter::new(23, "ANSI_1252");
    w2.write_basic_header(100.0);
    w2.write_rc(1);
    w2.push_handle(0);
    w2.write_bd(500.0); // already world units (25 < 500 <= 50*100)
    w2.write_rc(2); // elev_ver = 2
    w2.write_rc(4 | 8); // leader_len + rot_angle present
    w2.write_2rd([0.0, 0.0]);
    w2.write_string("-5.700&=218.600");
    w2.write_bd(-5.7);
    w2.write_bd(1000.0); // unit_factor FIRST
    w2.write_bd(15.0); // leader_len SECOND
    w2.write_bd(std::f64::consts::FRAC_PI_2); // rot_angle THIRD
    let out2 = expand_custom_entity(&wrap_custom(w2.finish(AecClassKind::Elevation)), &doc);
    let (txt2, h2, rot2) = out2
        .entities
        .iter()
        .find_map(|e| match &e.kind {
            CadEntityKind::Text {
                raw_text,
                height,
                rotation_rad,
                ..
            } => Some((raw_text.as_str(), *height, *rotation_rad)),
            _ => None,
        })
        .expect("expected rotated dual elevation label");
    assert_eq!(txt2, "-5.700 218.600");
    assert!(
        (h2 - 500.0).abs() < 1e-6,
        "world-unit text_height=500 must not be double-scaled to 50000, got {h2}"
    );
    assert!(
        (rot2 - std::f64::consts::FRAC_PI_2).abs() < 1e-6,
        "rot_angle must be read after unit_factor and leader_len, got {rot2}"
    );

    // 3. Planar style (flags & 0x10) with corrupt huge text_height > 50*s falls back to 3.5*s,
    //    and target circle + crosshairs force Continuous linetype.
    let mut w3 = BitWriter::new(23, "ANSI_1252");
    w3.write_basic_header(100.0);
    w3.write_rc(1);
    w3.push_handle(0);
    w3.write_bd(99_999.0); // > 50*100 -> fallback 3.5 * 100 = 350.0
    w3.write_rc(2);
    w3.write_rc(0x10);
    w3.write_2rd([500.0, 500.0]);
    w3.write_string("");
    w3.write_bd(0.0);
    w3.write_bd(1000.0);
    let mut e3 = wrap_custom(w3.finish(AecClassKind::Elevation));
    e3.common.linetype = "DASH".to_string();
    let out3 = expand_custom_entity(&e3, &doc);
    let h3 = out3
        .entities
        .iter()
        .find_map(|e| match &e.kind {
            CadEntityKind::Text { height, .. } => Some(*height),
            _ => None,
        })
        .expect("expected planar elevation text");
    assert!((h3 - 350.0).abs() < 1e-6);
    assert!(out3
        .entities
        .iter()
        .filter(|e| matches!(
            e.kind,
            CadEntityKind::Line { .. } | CadEntityKind::Circle { .. }
        ))
        .all(|e| e.common.linetype == "Continuous"));
}

#[test]
fn wave3_r11_arrow_upright_rotation_world_height_percent_escape_spacing_and_continuous() {
    let doc = CadDocument::new("dwg");

    // 1. Downward vertical drainage arrow on DASH linetype with world-unit text_height=700,
    //    "0.5%%%" label, and coincident top/bottom positions.
    let mut w1 = BitWriter::new(23, "ANSI_1252");
    w1.write_basic_header(100.0);
    w1.write_rc(1);
    w1.push_handle(0);
    w1.write_bd(700.0); // world-unit height (must NOT become 70,000!)
    w1.write_rc(4); // ar_ver = 4
    w1.write_rc(1); // style_code
    w1.write_string("0.5%%%");
    w1.write_3bd([6_524_600.0, -1_972_000.0, 0.0]); // text_pos
    w1.write_curve_loop_2d(
        false,
        &[
            ([6_525_000.0, -1_970_000.0], 0.0),
            ([6_525_000.0, -1_974_000.0], 0.0),
        ],
    );
    w1.write_bd(3.0); // arrow_size
    w1.write_rc(0); // sub_style
    w1.write_bd(0.005); // slope
    w1.write_bit(1); // has_bottom = true
    w1.write_string("DOWN");
    w1.write_3bd([6_524_600.0, -1_972_000.0, 0.0]); // coincident bottom_pos!

    let mut e1 = wrap_custom(w1.finish(AecClassKind::Arrow));
    e1.common.linetype = "DASH".to_string();
    let out1 = expand_custom_entity(&e1, &doc);
    assert!(!out1.used_proxy_fallback);

    // Shaft polyline must force Continuous linetype.
    let shaft = out1
        .entities
        .iter()
        .find(|e| matches!(e.kind, CadEntityKind::LwPolyline { .. }))
        .expect("expected arrow shaft LwPolyline");
    assert_eq!(shaft.common.linetype, "Continuous");

    let texts1: Vec<([f64; 3], f64, f64, &str)> = out1
        .entities
        .iter()
        .filter_map(|e| match &e.kind {
            CadEntityKind::Text {
                ins_pt,
                height,
                rotation_rad,
                raw_text,
                ..
            } => Some((*ins_pt, *height, *rotation_rad, raw_text.as_str())),
            _ => None,
        })
        .collect();
    assert_eq!(texts1.len(), 2, "expected top and bottom labels");
    assert_eq!(
        xcad_dwg_sandbox::decode_single_line_text(texts1[0].3).plain_text(),
        "0.5%",
        "triple-percent must decode cleanly in single pass to %"
    );
    assert_eq!(texts1[1].3, "DOWN");
    for (pt, h, rot, lbl) in &texts1 {
        assert!(
            (*h - 700.0).abs() < 1e-6,
            "world-unit text_height=700 must not be rescaled for {lbl}, got {h}"
        );
        assert!(
            (*rot - std::f64::consts::FRAC_PI_2).abs() < 1e-6,
            "vertical arrow label {lbl} must rotate upright to +90 deg, got {rot}"
        );
        assert!(
            (pt[0] - 6_524_600.0).hypot(pt[1] + 1_972_000.0) < 2000.0,
            "label {lbl} must remain near arrow"
        );
    }
    let sep = (texts1[0].0[0] - texts1[1].0[0]).hypot(texts1[0].0[1] - texts1[1].0[1]);
    assert!(
        sep >= 700.0,
        "coincident bottom_pos must be offset away from top text (sep >= text_h=700), got {sep}"
    );

    // 2. Far-from-origin upward arrow with zero text_pos=[0,0,0] and "%%c50 0.55%%%"
    //    preserves %%c while normalizing %%% and guards against origin-flung text.
    let mut w2 = BitWriter::new(23, "ANSI_1252");
    w2.write_basic_header(100.0);
    w2.write_rc(1);
    w2.push_handle(0);
    w2.write_bd(3.0); // paper 3.0 -> 300.0
    w2.write_rc(2); // ar_ver = 2
    w2.write_rc(1);
    w2.write_string("%%c50 0.55%%%");
    w2.write_3bd([0.0, 0.0, 0.0]); // zero origin sentinel!
    w2.write_curve_loop_2d(
        false,
        &[
            ([6_525_000.0, -1_970_000.0], 0.0),
            ([6_525_000.0, -1_966_000.0], 0.0),
        ],
    );
    w2.write_bd(3.0);
    let out2 = expand_custom_entity(&wrap_custom(w2.finish(AecClassKind::Arrow)), &doc);
    let (pt2, rot2, txt2) = out2
        .entities
        .iter()
        .find_map(|e| match &e.kind {
            CadEntityKind::Text {
                ins_pt,
                rotation_rad,
                raw_text,
                ..
            } => Some((*ins_pt, *rotation_rad, raw_text.as_str())),
            _ => None,
        })
        .expect("expected guarded arrow text");
    assert_eq!(
        xcad_dwg_sandbox::decode_single_line_text(txt2).plain_text(),
        "\u{2300}50 0.55%"
    );
    assert!((rot2 - std::f64::consts::FRAC_PI_2).abs() < 1e-6);
    let dist_mid = (pt2[0] - 6_525_000.0).hypot(pt2[1] - (-1_968_000.0));
    assert!(
        dist_mid < 600.0,
        "zero text_pos on far-from-origin arrow must fall back near midpoint, got {pt2:?} (dist={dist_mid})"
    );
}

fn build_wall_v3(
    handle: u64,
    start_pt: [f64; 3],
    end_pt: [f64; 3],
    opening_ids: &[u64],
) -> CadEntity {
    let mut w = BitWriter::new(23, "ANSI_1252");
    w.write_basic_header(100.0);
    w.write_rc(3); // wall_ver = 3
    w.write_3bd(start_pt);
    w.write_3bd(end_pt);
    w.write_bd(0.0); // bulge
    w.write_bl(0); // flags
    w.write_bd(100.0); // left_w
    w.write_bd(100.0); // right_w
    w.write_bd(3000.0); // height
    w.write_rc(0); // usage
    w.write_bs(opening_ids.len() as u16);
    for &oh in opening_ids {
        w.push_handle(oh);
    }
    w.write_rc(1); // mat_code
    w.write_rc(0); // n_nodes
    w.write_bd(0.0); // insul_thick
    let mut ent = wrap_custom(w.finish(AecClassKind::Wall));
    ent.common.handle = handle;
    ent
}

#[allow(clippy::too_many_arguments)]
fn build_opening_v3(
    handle: u64,
    center_pt: [f64; 3],
    width: f64,
    rot_or_frame: f64,
    swing_mask: u8,
    open_type: u8,
    leaf_ratio: f64,
    label: &str,
    block2d_id: u64,
    dir_or_label_pt: [f64; 3],
    host_wall_id: u64,
    ext: Option<(f64, f64, bool)>, // (label_h_paper, d4_label_rot, show_label)
) -> CadEntity {
    let mut w = BitWriter::new(23, "ANSI_1252");
    w.write_basic_header(100.0);
    w.write_rc(3); // open_ver = 3
    w.write_3bd(center_pt);
    w.write_bd(width);
    w.write_bd(2200.0); // height
    w.write_bd(0.0); // sill_h
    w.write_bd(rot_or_frame);
    w.write_rc(swing_mask);
    w.write_rc(open_type);
    w.write_bd(leaf_ratio);
    w.write_string(label);
    w.push_handle(block2d_id);
    w.push_handle(0); // block3d_id
    w.write_3bd(dir_or_label_pt);
    w.push_handle(host_wall_id);
    if let Some((label_h_paper, d4_rot, show_label)) = ext {
        w.write_bs(0); // open_flags (u16 for open_ver > 1)
        if open_type <= 1 {
            w.write_bd(label_h_paper);
        }
        for _ in 0..5 {
            w.push_handle(0);
        }
        w.write_bd(0.0);
        w.write_bd(0.0);
        w.write_bd(0.0);
        w.write_bd(d4_rot);
        w.write_bs(0); // n_segs = 0
        w.write_bl(0); // i32
        w.write_bs(0); // u16
        w.write_bit(u8::from(!show_label)); // hide_label bit (0 = show, 1 = hide)
    }
    let mut ent = wrap_custom(w.finish(AecClassKind::Opening));
    ent.common.handle = handle;
    ent
}

fn register_non_empty_door_block(doc: &mut CadDocument, handle: u64, name: &str) {
    doc.block_handle_names.insert(handle, name.to_string());
    doc.blocks.insert(
        name.to_string(),
        xcad_dwg_sandbox::CadBlock {
            name: name.to_string(),
            base_pt: [0.0, 0.0, 0.0],
            entities: vec![CadEntity {
                common: CadEntityCommon::default(),
                kind: CadEntityKind::Line {
                    start: [-0.5, 0.0, 0.0],
                    end: [0.5, 0.0, 0.0],
                },
            }],
        },
    );
}

#[test]
fn wave3_r12_opening_explicit_dp_anchor_horizontal_label_block2d_and_swing_side() {
    let cp = [4_730_792.5, 305_910.0, 0.0];
    let dp_right = [4_731_186.0, 305_910.0, 0.0]; // +393.5 mm right of vertical wall

    // 1. Hosted on downward vertical wall (normal = [+1, 0]) with block2d_id=0x410E and explicit dp + d4[3]=0.0.
    let mut doc = CadDocument::new("dwg");
    register_non_empty_door_block(&mut doc, 0x410E, "DOOR_2D_DOUBLE");
    let wall_down = build_wall_v3(
        0x11436,
        [4_730_792.5, 308_000.0, 0.0],
        [4_730_792.5, 303_000.0, 0.0],
        &[0x11437],
    );
    let op1 = build_opening_v3(
        0x11437,
        cp,
        1500.0,
        3.0 * std::f64::consts::FRAC_PI_2,
        1, // bit 0 set, but dp on right side must govern swing_sign!
        0,
        0.0,
        "FM-A1522",
        0x410E,
        dp_right,
        0x11436,
        Some((3.5, 0.0, true)),
    );
    doc.layouts.push(CadLayout {
        name: "Model".to_string(),
        block_name: "*Model_Space".to_string(),
        is_paper: false,
        tab_order: 0,
        entities: vec![wall_down, op1],
    });
    expand_document_custom_entities(&mut doc);

    let op1_ents: Vec<&CadEntity> = doc.layouts[0]
        .entities
        .iter()
        .filter(|e| e.common.handle == 0x11437)
        .collect();
    // Must emit Insert for DOOR_2D_DOUBLE aligned to vertical wall (-pi/2) with swing_sign = +1.0
    let ins1 = op1_ents
        .iter()
        .find_map(|e| match &e.kind {
            CadEntityKind::Insert {
                block_name,
                ins_pt,
                scale,
                rotation_rad,
                ..
            } => Some((block_name.as_str(), *ins_pt, *scale, *rotation_rad)),
            _ => None,
        })
        .expect("expected 2D door block Insert for resolved block2d_id");
    assert_eq!(ins1.0, "DOOR_2D_DOUBLE");
    assert!((ins1.1[0] - cp[0]).abs() < 1e-6 && (ins1.1[1] - cp[1]).abs() < 1e-6);
    assert!((ins1.2[0] - 1500.0).abs() < 1e-6);
    assert!(
        (ins1.2[1] - 1500.0).abs() < 1e-6,
        "swing_sign must align with dp on +normal (+X) side, got scale {:?}",
        ins1.2
    );
    assert!((ins1.3 + std::f64::consts::FRAC_PI_2).abs() < 1e-6);
    assert!(
        !op1_ents
            .iter()
            .any(|e| matches!(e.kind, CadEntityKind::Arc { .. })),
        "resolved block2d Insert must not emit duplicate procedural door arcs"
    );
    // Label must land directly at dp=[4731186, 305910] with horizontal 0.0 rad rotation
    let lbl1 = op1_ents
        .iter()
        .find_map(|e| match &e.kind {
            CadEntityKind::Text {
                ins_pt,
                height,
                rotation_rad,
                raw_text,
                ..
            } => Some((*ins_pt, *height, *rotation_rad, raw_text.as_str())),
            _ => None,
        })
        .expect("expected opening label Text");
    assert_eq!(lbl1.3, "FM-A1522");
    assert!(
        (lbl1.0[0] - dp_right[0]).abs() < 1e-6 && (lbl1.0[1] - dp_right[1]).abs() < 1e-6,
        "label must anchor directly at explicit dp={dp_right:?}, got {:?}",
        lbl1.0
    );
    assert!(
        lbl1.2.abs() < 1e-6,
        "label rotation must be 0.0 horizontal from d4[3], got {}",
        lbl1.2
    );
    assert!((lbl1.1 - 350.0).abs() < 1e-6);

    // 2. Upward vertical wall (normal = [-1, 0]) with dp STILL on right (+X) flips swing_sign to -1.0
    //    so door still swings into +X side!
    let mut doc_up = CadDocument::new("dwg");
    register_non_empty_door_block(&mut doc_up, 0x410E, "DOOR_2D_DOUBLE");
    let wall_up = build_wall_v3(
        0x11436,
        [4_730_792.5, 303_000.0, 0.0],
        [4_730_792.5, 308_000.0, 0.0],
        &[0x11437],
    );
    let op2 = build_opening_v3(
        0x11437,
        cp,
        1500.0,
        std::f64::consts::FRAC_PI_2,
        0,
        0,
        0.0,
        "FM-A1522",
        0x410E,
        dp_right,
        0x11436,
        Some((3.5, 0.0, true)),
    );
    doc_up.layouts.push(CadLayout {
        name: "Model".to_string(),
        block_name: "*Model_Space".to_string(),
        is_paper: false,
        tab_order: 0,
        entities: vec![wall_up, op2],
    });
    expand_document_custom_entities(&mut doc_up);
    let ins2_sy = doc_up.layouts[0]
        .entities
        .iter()
        .find_map(|e| match &e.kind {
            CadEntityKind::Insert { scale, .. } => Some(scale[1]),
            _ => None,
        })
        .expect("expected Insert for upward wall");
    assert!(
        (ins2_sy + 1500.0).abs() < 1e-6,
        "upward wall normal=[-1,0] with dp on +X must set scale.y = -1500.0, got {ins2_sy}"
    );

    // 3. show_label = false in open_ver=3 tail suppresses label emission.
    let op_hidden = build_opening_v3(
        0x200,
        cp,
        900.0,
        0.0,
        0,
        0,
        0.0,
        "HIDDEN-LBL",
        0,
        dp_right,
        0,
        Some((3.5, 0.0, false)),
    );
    let out_hidden = expand_custom_entity(&op_hidden, &doc);
    assert!(
        !out_hidden
            .entities
            .iter()
            .any(|e| matches!(e.kind, CadEntityKind::Text { .. })),
        "show_label=false must suppress opening label"
    );

    // 4. Short synthetic stream (no ext tail), block2d_id=0, open_type=0:
    //    swing_mask=2 with leaf_ratio=0.0 must draw SINGLE door (1 Arc), NOT double door;
    //    leaf_ratio=0.5 explicitly in (0.1, 0.9) draws DOUBLE door (2 Arcs).
    let op_single = build_opening_v3(
        0x201,
        [1000.0, 2000.0, 0.0],
        900.0,
        std::f64::consts::FRAC_PI_2, // vertical standalone orientation!
        2,                           // bit 1 set, but leaf_ratio == 0.0!
        0,
        0.0,
        "SINGLE",
        0,
        [1400.0, 2000.0, 0.0], // nearby explicit dp right of vertical wall
        0,
        None,
    );
    let out_single = expand_custom_entity(&op_single, &doc);
    let single_arcs = out_single
        .entities
        .iter()
        .filter(|e| matches!(e.kind, CadEntityKind::Arc { .. }))
        .count();
    assert_eq!(
        single_arcs, 1,
        "open_type=0 with swing_mask=2 and leaf_ratio=0.0 must emit 1 single-door Arc"
    );
    // Standalone vertical wall (rot_or_frame=pi/2) with perpendicular dp=[1400,2000] must place label
    // horizontally (0.0 rad) at dp=[1400,2000] even without ext tail!
    let single_lbl = out_single
        .entities
        .iter()
        .find_map(|e| match &e.kind {
            CadEntityKind::Text {
                ins_pt,
                rotation_rad,
                ..
            } => Some((*ins_pt, *rotation_rad)),
            _ => None,
        })
        .expect("expected SINGLE label");
    assert!((single_lbl.0[0] - 1400.0).abs() < 1e-6 && (single_lbl.0[1] - 2000.0).abs() < 1e-6);
    assert!(
        single_lbl.1.abs() < 1e-6,
        "perpendicular dp on vertical standalone wall must default to horizontal 0.0 rad, got {}",
        single_lbl.1
    );

    let op_double = build_opening_v3(
        0x202,
        [1000.0, 2000.0, 0.0],
        1500.0,
        0.0,
        0,
        0,
        0.5, // explicitly in (0.1, 0.9)
        "DOUBLE",
        0,
        [1.0, 0.0, 0.0], // unit tangent vector
        0,
        None,
    );
    let out_double = expand_custom_entity(&op_double, &doc);
    let double_arcs = out_double
        .entities
        .iter()
        .filter(|e| matches!(e.kind, CadEntityKind::Arc { .. }))
        .count();
    assert_eq!(
        double_arcs, 2,
        "open_type=0 with explicit leaf_ratio=0.5 in (0.1, 0.9) must emit 2 double-door Arcs"
    );
}

#[test]
fn wave3_integrated_multileader_elevation_arrow_opening_document() {
    for kind in [
        AecClassKind::MultiLeader,
        AecClassKind::Elevation,
        AecClassKind::Arrow,
        AecClassKind::Opening,
    ] {
        assert_eq!(
            AecClassKind::from_dxf_name(kind.canonical_dxf_name()),
            Some(kind)
        );
    }

    let mut doc = CadDocument::new("dwg");
    register_non_empty_door_block(&mut doc, 0x410E, "DOOR_2D_DOUBLE");

    // 1. MultiLeader on DASH layer: multi-line bottom with \U+00B3 + -1000.0 sentinel tail
    let mut w_ml = BitWriter::new(23, "ANSI_1252");
    w_ml.write_basic_header(100.0);
    w_ml.write_rc(1);
    w_ml.push_handle(0);
    w_ml.write_bd(3.5);
    w_ml.write_rc(3);
    w_ml.write_rc(0);
    w_ml.write_2rd([6_525_000.0, -1_975_000.0]);
    w_ml.write_bd(40.0);
    w_ml.write_rc(1); // header arrow_type = dot
    w_ml.write_string("FLOW-ROUTE");
    w_ml.write_string("FAN-UNIT\r\nL:250m\\U+00B3/h\r\nP:120Pa\r\nN:0.06kW");
    w_ml.write_rc(1);
    w_ml.write_2rd([6_524_000.0, -1_976_000.0]);
    w_ml.write_bd(3.0);
    w_ml.write_bd(-1000.0);
    w_ml.write_rc(3);
    let mut ent_ml = wrap_custom(w_ml.finish(AecClassKind::MultiLeader));
    ent_ml.common.handle = 0x3001;
    ent_ml.common.linetype = "DASH".to_string();

    // 2. Dual Elevation with unit_factor=1000.0 and world-unit height=400.0 on DASH layer
    let mut w_el = BitWriter::new(23, "ANSI_1252");
    w_el.write_basic_header(100.0);
    w_el.write_rc(1);
    w_el.push_handle(0);
    w_el.write_bd(400.0);
    w_el.write_rc(2);
    w_el.write_rc(0);
    w_el.write_2rd([6_522_000.0, -1_965_000.0]);
    w_el.write_string("-5.800&218.500");
    w_el.write_bd(-5.8);
    w_el.write_bd(1000.0);
    let mut ent_el = wrap_custom(w_el.finish(AecClassKind::Elevation));
    ent_el.common.handle = 0x3002;
    ent_el.common.linetype = "DASH".to_string();

    // 3. Vertical drainage Arrow with world-unit height=700.0, "0.5%%%", coincident bottom "DOWN"
    let mut w_ar = BitWriter::new(23, "ANSI_1252");
    w_ar.write_basic_header(100.0);
    w_ar.write_rc(1);
    w_ar.push_handle(0);
    w_ar.write_bd(700.0);
    w_ar.write_rc(4);
    w_ar.write_rc(1);
    w_ar.write_string("0.5%%%");
    w_ar.write_3bd([6_525_400.0, -1_972_000.0, 0.0]);
    w_ar.write_curve_loop_2d(
        false,
        &[
            ([6_525_000.0, -1_970_000.0], 0.0),
            ([6_525_000.0, -1_974_000.0], 0.0),
        ],
    );
    w_ar.write_bd(3.0);
    w_ar.write_rc(0);
    w_ar.write_bd(0.005);
    w_ar.write_bit(1);
    w_ar.write_string("DOWN");
    w_ar.write_3bd([6_525_400.0, -1_972_000.0, 0.0]);
    let mut ent_ar = wrap_custom(w_ar.finish(AecClassKind::Arrow));
    ent_ar.common.handle = 0x3003;
    ent_ar.common.linetype = "DASH".to_string();

    // 4. Vertical Wall + hosted Opening with non-empty block2d + explicit dp + horizontal d4[3]=0.0
    let wall = build_wall_v3(
        0x3004,
        [6_523_000.0, -1_976_000.0, 0.0],
        [6_523_000.0, -1_980_000.0, 0.0],
        &[0x3005],
    );
    let opening = build_opening_v3(
        0x3005,
        [6_523_000.0, -1_978_000.0, 0.0],
        1500.0,
        3.0 * std::f64::consts::FRAC_PI_2,
        1,
        0,
        0.0,
        "FM-1522",
        0x410E,
        [6_523_393.5, -1_978_000.0, 0.0],
        0x3004,
        Some((3.5, 0.0, true)),
    );

    doc.layouts.push(CadLayout {
        name: "Model".to_string(),
        block_name: "*Model_Space".to_string(),
        is_paper: false,
        tab_order: 0,
        entities: vec![ent_ml, ent_el, ent_ar, wall, opening],
    });
    expand_document_custom_entities(&mut doc);

    let ents = &doc.layouts[0].entities;

    // MultiLeader checks (R08 + R09)
    let ml_texts: Vec<([f64; 3], &str)> = ents
        .iter()
        .filter(|e| e.common.handle == 0x3001)
        .filter_map(|e| match &e.kind {
            CadEntityKind::Text {
                ins_pt, raw_text, ..
            } => Some((*ins_pt, raw_text.as_str())),
            _ => None,
        })
        .collect();
    assert_eq!(ml_texts.len(), 5, "expected 1 top + 4 bottom stacked lines");
    assert!(ml_texts.iter().any(|(_, t)| t.contains('\u{00B3}')));
    assert!(
        ml_texts
            .iter()
            .all(|(p, _)| (p[0] - 6_525_000.0).abs() < 1e-6),
        "MultiLeader texts must stay at shelf left without sentinel fling"
    );
    assert!(ents
        .iter()
        .filter(|e| e.common.handle == 0x3001
            && matches!(
                e.kind,
                CadEntityKind::Line { .. } | CadEntityKind::Circle { .. }
            ))
        .all(|e| e.common.linetype == "Continuous"));

    // Elevation checks (R10)
    let el_txt = ents
        .iter()
        .filter(|e| e.common.handle == 0x3002)
        .find_map(|e| match &e.kind {
            CadEntityKind::Text {
                raw_text, height, ..
            } => Some((raw_text.as_str(), *height)),
            _ => None,
        })
        .expect("expected Elevation text");
    assert_eq!(el_txt.0, "-5.800 218.500");
    assert!((el_txt.1 - 400.0).abs() < 1e-6);
    assert!(ents
        .iter()
        .filter(|e| e.common.handle == 0x3002 && matches!(e.kind, CadEntityKind::Line { .. }))
        .all(|e| e.common.linetype == "Continuous"));

    // Arrow checks (R11)
    assert!(ents
        .iter()
        .filter(|e| e.common.handle == 0x3003 && matches!(e.kind, CadEntityKind::LwPolyline { .. }))
        .all(|e| e.common.linetype == "Continuous"));
    let ar_texts: Vec<([f64; 3], f64, f64, String)> = ents
        .iter()
        .filter(|e| e.common.handle == 0x3003)
        .filter_map(|e| match &e.kind {
            CadEntityKind::Text {
                ins_pt,
                height,
                rotation_rad,
                raw_text,
                ..
            } => Some((
                *ins_pt,
                *height,
                *rotation_rad,
                xcad_dwg_sandbox::decode_single_line_text(raw_text).plain_text(),
            )),
            _ => None,
        })
        .collect();
    assert_eq!(ar_texts.len(), 2);
    assert_eq!(ar_texts[0].3, "0.5%");
    assert_eq!(ar_texts[1].3, "DOWN");
    assert!((ar_texts[0].1 - 700.0).abs() < 1e-6);
    assert!((ar_texts[0].2 - std::f64::consts::FRAC_PI_2).abs() < 1e-6);
    let sep = (ar_texts[0].0[0] - ar_texts[1].0[0]).hypot(ar_texts[0].0[1] - ar_texts[1].0[1]);
    assert!(sep >= 700.0);

    // Opening checks (R12)
    assert!(ents.iter().any(|e| {
        e.common.handle == 0x3005
            && matches!(
                &e.kind,
                CadEntityKind::Insert { block_name, scale, .. }
                    if block_name == "DOOR_2D_DOUBLE" && (scale[1] - 1500.0).abs() < 1e-6
            )
    }));
    assert!(ents.iter().any(|e| {
        e.common.handle == 0x3005
            && matches!(
                &e.kind,
                CadEntityKind::Text { ins_pt, rotation_rad, raw_text, .. }
                    if raw_text == "FM-1522"
                        && (ins_pt[0] - 6_523_393.5).abs() < 1e-6
                        && (ins_pt[1] + 1_978_000.0).abs() < 1e-6
                        && rotation_rad.abs() < 1e-6
            )
    }));
}

#[test]
fn wave3_codex_r12_translated_dp_near_origin_and_unequal_door_ratio() {
    let mut doc = CadDocument::new("dwg");
    register_non_empty_door_block(&mut doc, 0x410E, "DOOR_2D_DOUBLE");

    // 1. Finding 1: R12 translated so dp = [5.0, 5.0, 0.0] (dp_mag = 7.07 <= 10.0)
    //    and center_pt = [-388.5, -3.0, 0.0] on a downward vertical wall (normal = [+1, 0]).
    //    Must still recognize dp as explicit anchor (identical swing side + horizontal label at (5, 5)).
    let cp = [-388.5, -3.0, 0.0];
    let dp_near_origin = [5.0, 5.0, 0.0];
    let wall_down = build_wall_v3(
        0x21436,
        [-388.5, 2000.0, 0.0],
        [-388.5, -2000.0, 0.0],
        &[0x21437],
    );
    let op = build_opening_v3(
        0x21437,
        cp,
        1500.0,
        3.0 * std::f64::consts::FRAC_PI_2,
        1, // bit 0 set, overridden by dp on +normal (+X) side
        0,
        0.0,
        "FM-NEAR-ORIGIN",
        0x410E,
        dp_near_origin,
        0x21436,
        Some((3.5, 0.0, true)),
    );
    doc.layouts.push(CadLayout {
        name: "Model".to_string(),
        block_name: "*Model_Space".to_string(),
        is_paper: false,
        tab_order: 0,
        entities: vec![wall_down, op],
    });
    expand_document_custom_entities(&mut doc);

    let op_ents: Vec<&CadEntity> = doc.layouts[0]
        .entities
        .iter()
        .filter(|e| e.common.handle == 0x21437)
        .collect();
    let ins_sy = op_ents
        .iter()
        .find_map(|e| match &e.kind {
            CadEntityKind::Insert { scale, .. } => Some(scale[1]),
            _ => None,
        })
        .expect("expected 2D door Insert near origin");
    assert!(
        (ins_sy - 1500.0).abs() < 1e-6,
        "translated dp=[5,5] on +normal side must keep swing_sign=+1.0 (scale.y=+1500), got {ins_sy}"
    );
    let (lbl_pt, lbl_rot) = op_ents
        .iter()
        .find_map(|e| match &e.kind {
            CadEntityKind::Text {
                ins_pt,
                rotation_rad,
                raw_text,
                ..
            } if raw_text == "FM-NEAR-ORIGIN" => Some((*ins_pt, *rotation_rad)),
            _ => None,
        })
        .expect("expected FM-NEAR-ORIGIN label");
    assert!(
        (lbl_pt[0] - 5.0).abs() < 1e-6 && (lbl_pt[1] - 5.0).abs() < 1e-6,
        "translated explicit dp=[5,5] must anchor label at (5,5), got {lbl_pt:?}"
    );
    assert!(
        lbl_rot.abs() < 1e-6,
        "translated explicit dp label must remain horizontal 0.0 rad, got {lbl_rot}"
    );

    // 2. Finding 2: open_type == 7 with leaf_ratio = 0.08 renders 8% / 92% unequal leaves (not 50%/50%).
    let op_unequal = build_opening_v3(
        0x21438,
        [1000.0, 2000.0, 0.0],
        1000.0,
        0.0,
        0,
        7,    // unequal double door
        0.08, // 8% / 92%
        "UNEQUAL-7",
        0,
        [1.0, 0.0, 0.0],
        0,
        None,
    );
    let out_unequal = expand_custom_entity(&op_unequal, &doc);
    let mut arc_radii: Vec<f64> = out_unequal
        .entities
        .iter()
        .filter_map(|e| match e.kind {
            CadEntityKind::Arc { radius, .. } => Some(radius),
            _ => None,
        })
        .collect();
    arc_radii.sort_by(|a, b| a.total_cmp(b));
    assert_eq!(arc_radii.len(), 2, "open_type=7 must emit 2 door arcs");
    assert!(
        (arc_radii[0] - 80.0).abs() < 1e-6 && (arc_radii[1] - 920.0).abs() < 1e-6,
        "open_type=7 leaf_ratio=0.08 must emit 80mm / 920mm radii, got {arc_radii:?}"
    );
}

#[test]
fn wave3_codex_arrow_origin_tail_label_multileader_legacy_v4_and_elevation_amp() {
    let doc = CadDocument::new("dwg");

    // 1. Finding 3: Arrow (0, 0) -> (2000, 0) with explicit text_pos = (0, 0, 0) preserves tail label at (0, 0).
    let mut w_ar = BitWriter::new(23, "ANSI_1252");
    w_ar.write_basic_header(100.0);
    w_ar.write_rc(1);
    w_ar.push_handle(0);
    w_ar.write_bd(3.0);
    w_ar.write_rc(2);
    w_ar.write_rc(1);
    w_ar.write_string("TAIL-ZERO");
    w_ar.write_3bd([0.0, 0.0, 0.0]);
    w_ar.write_curve_loop_2d(false, &[([0.0, 0.0], 0.0), ([2000.0, 0.0], 0.0)]);
    w_ar.write_bd(3.0);
    let out_ar = expand_custom_entity(&wrap_custom(w_ar.finish(AecClassKind::Arrow)), &doc);
    let ar_pt = out_ar
        .entities
        .iter()
        .find_map(|e| match &e.kind {
            CadEntityKind::Text {
                ins_pt, raw_text, ..
            } if raw_text == "TAIL-ZERO" => Some(*ins_pt),
            _ => None,
        })
        .expect("expected TAIL-ZERO text");
    assert!(
        ar_pt[0].abs() < 1e-6 && ar_pt[1].abs() < 1e-6,
        "arrow starting at (0,0) with explicit text_pos=(0,0) must stay at (0,0), got {ar_pt:?}"
    );

    // 2. Finding 4: ml_ver=4 with pre_arrow_type=0 and legacy tail (1.5, 1.0, 1u8) emits dot Circle and gap_wcs=100,
    //    while ml_ver=4 with pre_arrow_type=0 and sentinel -1000.0 tail keeps gap_wcs=0 and no dot.
    let mut w_v4 = BitWriter::new(23, "ANSI_1252");
    w_v4.write_basic_header(100.0);
    w_v4.write_rc(1);
    w_v4.push_handle(0);
    w_v4.write_bd(3.5);
    w_v4.write_rc(4); // ml_ver = 4
    w_v4.write_rc(0);
    w_v4.write_2rd([5000.0, 1000.0]);
    w_v4.write_bd(30.0); // shelf_len = 3000.0
    w_v4.write_rc(0); // pre_arrow_type = 0
    w_v4.write_string("LEGACY-V4");
    w_v4.write_string("");
    w_v4.write_rc(1);
    w_v4.write_2rd([4500.0, 500.0]);
    w_v4.write_bd(1.5); // arrow_size_paper
    w_v4.write_bd(1.0); // valid legacy text_gap_paper in 0.0..=5.0 -> gap_wcs = 100.0
    w_v4.write_rc(1); // tail_arrow_type = 1 (dot Circle)
    let out_v4 = expand_custom_entity(&wrap_custom(w_v4.finish(AecClassKind::MultiLeader)), &doc);
    assert!(
        out_v4.entities.iter().any(|e| matches!(
            &e.kind,
            CadEntityKind::Circle { radius, .. } if (*radius - 75.0).abs() < 1e-6
        )),
        "legacy ml_ver=4 with pre_arrow_type=0 and tail_arrow_type=1 must emit dot Circle: {:?}",
        out_v4.entities
    );
    let v4_x = out_v4
        .entities
        .iter()
        .find_map(|e| match &e.kind {
            CadEntityKind::Text {
                ins_pt, raw_text, ..
            } if raw_text == "LEGACY-V4" => Some(ins_pt[0]),
            _ => None,
        })
        .expect("expected LEGACY-V4 text");
    assert!(
        (v4_x - 5100.0).abs() < 1e-6,
        "legacy ml_ver=4 gap=1.0*100 must shift text_x to 5100.0, got {v4_x}"
    );

    let mut w_v4_sent = BitWriter::new(23, "ANSI_1252");
    w_v4_sent.write_basic_header(100.0);
    w_v4_sent.write_rc(1);
    w_v4_sent.push_handle(0);
    w_v4_sent.write_bd(3.5);
    w_v4_sent.write_rc(4);
    w_v4_sent.write_rc(0);
    w_v4_sent.write_2rd([5000.0, 1000.0]);
    w_v4_sent.write_bd(30.0);
    w_v4_sent.write_rc(0);
    w_v4_sent.write_string("SENTINEL-V4");
    w_v4_sent.write_string("");
    w_v4_sent.write_rc(1);
    w_v4_sent.write_2rd([4500.0, 500.0]);
    w_v4_sent.write_bd(3.0);
    w_v4_sent.write_bd(-1000.0); // sentinel -> ignored!
    w_v4_sent.write_rc(1);
    let out_v4_sent = expand_custom_entity(
        &wrap_custom(w_v4_sent.finish(AecClassKind::MultiLeader)),
        &doc,
    );
    assert!(
        !out_v4_sent
            .entities
            .iter()
            .any(|e| matches!(e.kind, CadEntityKind::Circle { .. })),
        "ml_ver=4 with -1000.0 sentinel tail must not emit dot Circle"
    );
    let sent_x = out_v4_sent
        .entities
        .iter()
        .find_map(|e| match &e.kind {
            CadEntityKind::Text {
                ins_pt, raw_text, ..
            } if raw_text == "SENTINEL-V4" => Some(ins_pt[0]),
            _ => None,
        })
        .expect("expected SENTINEL-V4 text");
    assert!(
        (sent_x - 5000.0).abs() < 1e-6,
        "ml_ver=4 with -1000.0 sentinel tail must keep zero gap shift (5000.0), got {sent_x}"
    );

    // 3. Finding 5: Elevation replaces "&=" and numeric-bounded "&", while preserving literal "&" in "PUMP & SUMP".
    let run_elev = |override_str: &str| -> String {
        let mut w = BitWriter::new(23, "ANSI_1252");
        w.write_basic_header(100.0);
        w.write_rc(1);
        w.push_handle(0);
        w.write_bd(3.5);
        w.write_rc(2);
        w.write_rc(0);
        w.write_2rd([0.0, 0.0]);
        w.write_string(override_str);
        w.write_bd(0.0);
        w.write_bd(1000.0);
        let out = expand_custom_entity(&wrap_custom(w.finish(AecClassKind::Elevation)), &doc);
        out.entities
            .iter()
            .find_map(|e| match &e.kind {
                CadEntityKind::Text { raw_text, .. } => Some(raw_text.clone()),
                _ => None,
            })
            .expect("expected elevation text")
    };
    assert_eq!(run_elev("-5.800&218.500"), "-5.800 218.500");
    assert_eq!(run_elev("-5.700&=218.600"), "-5.700 218.600");
    assert_eq!(run_elev("PUMP & SUMP"), "PUMP & SUMP");
}

#[test]
fn wave3_codex_round2_ml_v1_tail_nonunit_dir_empty_block2d_and_single_pass_percent() {
    let mut doc = CadDocument::new("dwg");

    // 1. Finding 1: ml_ver = 1 with pre_arrow_type = 0 and legacy tail (1.5, 1.0, 1) emits dot Circle.
    let mut w_ml1 = BitWriter::new(23, "ANSI_1252");
    w_ml1.write_basic_header(100.0);
    w_ml1.write_rc(1);
    w_ml1.push_handle(0);
    w_ml1.write_bd(3.5);
    w_ml1.write_rc(1); // ml_ver = 1
    w_ml1.write_rc(0);
    w_ml1.write_2rd([1000.0, 1000.0]);
    w_ml1.write_bd(20.0);
    w_ml1.write_rc(0); // pre_arrow_type = 0
    w_ml1.write_string("YJV-4x25");
    w_ml1.write_string("SC50-WC");
    w_ml1.write_rc(1);
    w_ml1.write_2rd([200.0, 200.0]);
    w_ml1.write_bd(1.5);
    w_ml1.write_bd(1.0);
    w_ml1.write_rc(1); // tail_arrow_type = 1 (dot Circle)
    let out_ml1 = expand_custom_entity(&wrap_custom(w_ml1.finish(AecClassKind::MultiLeader)), &doc);
    assert!(
        out_ml1.entities.iter().any(|e| matches!(
            &e.kind,
            CadEntityKind::Circle { radius, .. } if (*radius - 75.0).abs() < 1e-6
        )),
        "ml_ver=1 with pre_arrow_type=0 and legacy tail (1.5, 1.0, 1) must emit dot Circle: {:?}",
        out_ml1.entities
    );

    // 2. Finding 2: Unhosted !has_ext opening with non-unit direction vector [0.0, 2.0, 0.0]
    //    must normalize [0, 2] to vertical tangent (0, 1), NOT fall back to horizontal (1, 0).
    let op_nonunit = build_opening_v3(
        0x4001,
        [5000.0, 6000.0, 0.0],
        1000.0,
        0.0, // rot_or_frame = 0 (horizontal), must be overridden by legacy dir_vec [0, 2, 0]
        0,
        0,
        0.0,
        "VERT-DIR",
        0,
        [0.0, 2.0, 0.0], // non-unit legacy direction vector along +Y
        0,
        None, // !has_ext
    );
    let out_nonunit = expand_custom_entity(&op_nonunit, &doc);
    // Jamb lines for a vertical opening (tx=0, ty=1, nx=-1, ny=0) are horizontal at y = 6000 ± 500!
    assert!(
        out_nonunit.entities.iter().any(|e| matches!(
            &e.kind,
            CadEntityKind::Line { start, end }
                if (start[1] - 6500.0).abs() < 1e-6
                    && (end[1] - 6500.0).abs() < 1e-6
                    && (start[0] - end[0]).abs() > 100.0
        )),
        "unhosted !has_ext opening with dir_vec=[0,2,0] must orient vertically: {:?}",
        out_nonunit.entities
    );

    // 3. Finding 3: Empty block2d definition (or missing block2d definition) falls back to procedural
    //    door leaves + swing arcs instead of emitting an empty Insert.
    doc.block_handle_names
        .insert(0x410F, "EMPTY_DOOR_BLK".to_string());
    doc.blocks.insert(
        "EMPTY_DOOR_BLK".to_string(),
        xcad_dwg_sandbox::CadBlock {
            name: "EMPTY_DOOR_BLK".to_string(),
            base_pt: [0.0, 0.0, 0.0],
            entities: Vec::new(), // empty!
        },
    );
    doc.block_handle_names
        .insert(0x4110, "MISSING_DOOR_BLK".to_string());
    for blk_h in [0x410F_u64, 0x4110_u64] {
        let op_empty = build_opening_v3(
            0x4002,
            [2000.0, 2000.0, 0.0],
            900.0,
            0.0,
            0,
            0,
            0.0,
            "FALLBACK",
            blk_h,
            [1.0, 0.0, 0.0],
            0,
            None,
        );
        let out_empty = expand_custom_entity(&op_empty, &doc);
        assert!(
            !out_empty
                .entities
                .iter()
                .any(|e| matches!(e.kind, CadEntityKind::Insert { .. })),
            "empty/missing block2d ({blk_h:#x}) must not emit an empty Insert"
        );
        assert!(
            out_empty
                .entities
                .iter()
                .any(|e| matches!(e.kind, CadEntityKind::Arc { .. })),
            "empty/missing block2d ({blk_h:#x}) must fall back to procedural door Arc"
        );
    }

    // 4. Finding 4: Arrow with "%%%%d" does NOT double-decode to '°'; single-pass decode yields "%%d".
    let mut w_pct = BitWriter::new(23, "ANSI_1252");
    w_pct.write_basic_header(100.0);
    w_pct.write_rc(1);
    w_pct.push_handle(0);
    w_pct.write_bd(3.0);
    w_pct.write_rc(2);
    w_pct.write_rc(1);
    w_pct.write_string("%%%%d");
    w_pct.write_3bd([500.0, 150.0, 0.0]);
    w_pct.write_curve_loop_2d(false, &[([0.0, 0.0], 0.0), ([1000.0, 0.0], 0.0)]);
    w_pct.write_bd(3.0);
    let out_pct = expand_custom_entity(&wrap_custom(w_pct.finish(AecClassKind::Arrow)), &doc);
    let raw_pct = out_pct
        .entities
        .iter()
        .find_map(|e| match &e.kind {
            CadEntityKind::Text { raw_text, .. } => Some(raw_text.as_str()),
            _ => None,
        })
        .expect("expected arrow text");
    assert_eq!(
        xcad_dwg_sandbox::decode_single_line_text(raw_pct).plain_text(),
        "%%d",
        "%%%%d must single-pass decode to literal %%d, not degree symbol"
    );
}

#[test]
fn wave3_codex_round3_meter_opening_proxy_block_fallback_and_legacy_gap_6() {
    // 1. Meter-scale R12 opening (w = 0.9, cp = [0, 0], dp = [0.3935, 0.008]) behaves
    //    identically to its millimeter equivalent (swing_sign = +1.0, horizontal label at dp).
    let mut doc = CadDocument::new("dwg");
    register_non_empty_door_block(&mut doc, 0x4201, "DOOR_2D_METER");
    let wall_m = build_wall_v3(
        0x4202,
        [0.0, 2.0, 0.0],
        [0.0, -2.0, 0.0], // downward vertical wall -> normal = [+1, 0]
        &[0x4203],
    );
    let op_m = build_opening_v3(
        0x4203,
        [0.0, 0.0, 0.0],
        0.9, // meter-scale width
        3.0 * std::f64::consts::FRAC_PI_2,
        1, // bit 0 set, overridden by dp on +normal side
        0,
        0.0,
        "FM-METER",
        0x4201,
        [0.3935, 0.008, 0.0],
        0x4202,
        Some((3.5, 0.0, true)),
    );
    doc.layouts.push(CadLayout {
        name: "Model".to_string(),
        block_name: "*Model_Space".to_string(),
        is_paper: false,
        tab_order: 0,
        entities: vec![wall_m, op_m],
    });
    expand_document_custom_entities(&mut doc);

    let m_ents: Vec<&CadEntity> = doc.layouts[0]
        .entities
        .iter()
        .filter(|e| e.common.handle == 0x4203)
        .collect();
    let m_sy = m_ents
        .iter()
        .find_map(|e| match &e.kind {
            CadEntityKind::Insert {
                block_name, scale, ..
            } if block_name == "DOOR_2D_METER" => Some(scale[1]),
            _ => None,
        })
        .expect("expected meter-scale DOOR_2D_METER Insert");
    assert!(
        (m_sy - 0.9).abs() < 1e-6,
        "meter-scale dp=[0.3935,0.008] must align swing_sign=+1.0 (scale.y=+0.9), got {m_sy}"
    );
    let m_lbl = m_ents
        .iter()
        .find_map(|e| match &e.kind {
            CadEntityKind::Text {
                ins_pt,
                rotation_rad,
                raw_text,
                ..
            } if raw_text == "FM-METER" => Some((*ins_pt, *rotation_rad)),
            _ => None,
        })
        .expect("expected FM-METER label");
    assert!((m_lbl.0[0] - 0.3935).abs() < 1e-6 && (m_lbl.0[1] - 0.008).abs() < 1e-6);
    assert!(m_lbl.1.abs() < 1e-6);

    // 2. Block containing ONLY an unexpandable unknown CustomProxy with empty proxy_graphics
    //    must NOT be treated as drawable; Opening must fall back to procedural door Arc.
    let mut doc_proxy = CadDocument::new("dwg");
    doc_proxy
        .block_handle_names
        .insert(0x4204, "UNEXPANDABLE_PROXY_DOOR".to_string());
    doc_proxy.blocks.insert(
        "UNEXPANDABLE_PROXY_DOOR".to_string(),
        xcad_dwg_sandbox::CadBlock {
            name: "UNEXPANDABLE_PROXY_DOOR".to_string(),
            base_pt: [0.0, 0.0, 0.0],
            entities: vec![CadEntity {
                common: CadEntityCommon::default(),
                kind: CadEntityKind::CustomProxy(CadCustomEntity {
                    dxf_class_name: "UNKNOWN_OPAQUE_PROXY".to_string(),
                    dwg_version_code: 23,
                    original_data_format: 0,
                    proxy_graphics: Vec::new(),
                    entity_bits: Vec::new(),
                    num_entity_bits: 0,
                    has_string_stream: false,
                    str_start_bit: 0,
                    str_end_bit: 0,
                    linked_handles: Vec::new(),
                }),
            }],
        },
    );
    let op_proxy_blk = build_opening_v3(
        0x4205,
        [1000.0, 1000.0, 0.0],
        900.0,
        0.0,
        0,
        0,
        0.0,
        "PROXY-FB",
        0x4204,
        [1.0, 0.0, 0.0],
        0,
        None,
    );
    doc_proxy.layouts.push(CadLayout {
        name: "Model".to_string(),
        block_name: "*Model_Space".to_string(),
        is_paper: false,
        tab_order: 0,
        entities: vec![op_proxy_blk],
    });
    expand_document_custom_entities(&mut doc_proxy);
    assert!(
        !doc_proxy.layouts[0]
            .entities
            .iter()
            .any(|e| matches!(e.kind, CadEntityKind::Insert { .. })),
        "block containing only unexpandable empty proxy must not emit Insert"
    );
    assert!(
        doc_proxy.layouts[0]
            .entities
            .iter()
            .any(|e| matches!(e.kind, CadEntityKind::Arc { .. })),
        "block containing only unexpandable empty proxy must fall back to procedural door Arc"
    );

    // 3. Legacy MultiLeader with pre_arrow_type=0, gap=6.0 (in 0.0..=20.0), tail_arrow=1
    //    preserves both dot Circle and gap_wcs=600.0.
    let mut w_gap6 = BitWriter::new(23, "ANSI_1252");
    w_gap6.write_basic_header(100.0);
    w_gap6.write_rc(1);
    w_gap6.push_handle(0);
    w_gap6.write_bd(3.5);
    w_gap6.write_rc(4);
    w_gap6.write_rc(0);
    w_gap6.write_2rd([5000.0, 1000.0]);
    w_gap6.write_bd(40.0); // 4000mm shelf
    w_gap6.write_rc(0); // pre_arrow_type = 0
    w_gap6.write_string("GAP6");
    w_gap6.write_string("");
    w_gap6.write_rc(1);
    w_gap6.write_2rd([4500.0, 500.0]);
    w_gap6.write_bd(1.5);
    w_gap6.write_bd(6.0); // valid legacy gap in 0.0..=20.0 -> gap_wcs = 600.0
    w_gap6.write_rc(1); // tail dot Circle
    let out_gap6 =
        expand_custom_entity(&wrap_custom(w_gap6.finish(AecClassKind::MultiLeader)), &doc);
    assert!(
        out_gap6.entities.iter().any(|e| matches!(
            &e.kind,
            CadEntityKind::Circle { radius, .. } if (*radius - 75.0).abs() < 1e-6
        )),
        "legacy MultiLeader with gap=6.0 must still emit dot Circle"
    );
    let gap6_x = out_gap6
        .entities
        .iter()
        .find_map(|e| match &e.kind {
            CadEntityKind::Text {
                ins_pt, raw_text, ..
            } if raw_text == "GAP6" => Some(ins_pt[0]),
            _ => None,
        })
        .expect("expected GAP6 text");
    assert!(
        (gap6_x - 5600.0).abs() < 1e-6,
        "legacy MultiLeader with gap=6.0*100 must shift text_x to 5600.0, got {gap6_x}"
    );

    // 4. Arrow single-pass Unicode escape: "\\U+005CU+00B3" decodes via decode_single_line_text
    //    to literal "\\U+00B3" (not double-decoded to '³'), while "\\U+00B3" decodes to '³'.
    let mut w_uni = BitWriter::new(23, "ANSI_1252");
    w_uni.write_basic_header(100.0);
    w_uni.write_rc(1);
    w_uni.push_handle(0);
    w_uni.write_bd(3.0);
    w_uni.write_rc(4);
    w_uni.write_rc(1);
    w_uni.write_string("\\U+005CU+00B3");
    w_uni.write_3bd([500.0, 200.0, 0.0]);
    w_uni.write_curve_loop_2d(false, &[([0.0, 0.0], 0.0), ([1000.0, 0.0], 0.0)]);
    w_uni.write_bd(3.0);
    w_uni.write_rc(0);
    w_uni.write_bd(0.01);
    w_uni.write_bit(1);
    w_uni.write_string("m\\U+00B3/h");
    w_uni.write_3bd([500.0, -200.0, 0.0]);
    let out_uni = expand_custom_entity(&wrap_custom(w_uni.finish(AecClassKind::Arrow)), &doc);
    let uni_texts: Vec<String> = out_uni
        .entities
        .iter()
        .filter_map(|e| match &e.kind {
            CadEntityKind::Text { raw_text, .. } => {
                Some(xcad_dwg_sandbox::decode_single_line_text(raw_text).plain_text())
            }
            _ => None,
        })
        .collect();
    assert_eq!(uni_texts, vec!["\\U+00B3", "m\u{00B3}/h"]);
}

#[test]
fn r24_sheet_cell_text_style_aware_width_fitting_and_em_height_handles() {
    let mut doc = CadDocument::new("dwg");
    doc.header.codepage = "ANSI_936".to_string();
    doc.styles.push(xcad_dwg_sandbox::CadTextStyle {
        name: "_TEL_DIM".to_string(),
        font_file: "SIMPLEX".to_string(),
        bigfont_file: "HZTXT".to_string(),
        width_factor: 0.80,
        oblique_rad: 0.0,
    });
    doc.style_handle_names
        .insert(0x204E, "_TEL_DIM".to_string());
    doc.styles.push(xcad_dwg_sandbox::CadTextStyle {
        name: "TT_SIMHEI".to_string(),
        font_file: String::new(),
        bigfont_file: String::new(),
        width_factor: 0.80,
        oblique_rad: 0.0,
    });
    doc.style_handle_names
        .insert(0x204F, "TT_SIMHEI".to_string());
    doc.style_meta.insert(
        "TT_SIMHEI".to_string(),
        xcad_dwg_sandbox::ir::CadTextStyleMeta {
            fixed_height: 0.0,
            ttf_family: "SimHei".to_string(),
        },
    );

    let stamp = String::new();
    let mut w = BitWriter::new(23, "ANSI_936");
    // (1) AEC entity header: ver=10, sub_ver=17, empty stamp, unit_scale = 150.0
    w.write_rc(10);
    w.write_rc(17);
    w.write_string(&stamp);
    w.write_string(&encode_cipher_scalar("150.0", 17, &stamp)); // unit_scale
    w.write_string(&encode_cipher_scalar("0.0", 17, &stamp)); // base_elev
    w.write_string(&encode_cipher_scalar("0", 17, &stamp)); // assoc_mask
    w.write_bl(0); // prop_table
    w.write_string("TDBXDATAMAP_BLOCK_BEGIN_");
    w.write_string("TDBXDATAMAP_BLOCK_END_");
    w.write_string("SHEET");
    w.write_string(&encode_cipher_scalar("0", 17, &stamp)); // ext_flags

    // (2) sheet_ver = 5
    w.write_rc(5);
    // (3) default_cell_attr: style_id = 0x204E (_TEL_DIM), align = 5 (MC), margin_ratio = 0.20, text_h = 5.0
    write_sheet_cell_attr_v3_sub17(
        &mut w,
        Some(0x204E),
        Some(7),
        Some(5),
        Some(0.20),
        Some(5.0),
    );
    // (4)-(6) border styles
    write_sheet_line_style_v2_sub17(&mut w, 1);
    write_sheet_line_style_v2_sub17(&mut w, 1);
    write_sheet_line_style_v2_sub17(&mut w, 1);
    // (7) TitleHeader: show_title = 0
    write_sheet_row_v2_sub17(&mut w, 0, 7.0);
    write_sheet_cell_v3_sub17(&mut w, false, 0, "", 0, None);
    w.write_rc(2);
    w.write_rc(17);
    w.write_string(&encode_cipher_scalar("0", 17, ""));

    // (8) top_cur: sub_ver=17
    w.write_rc(17);
    // (9) n_cols = 1, col_w = 43.0 (6450.0 world units; pad = 150.0; avail_w = 6150.0)
    w.write_string(&encode_cipher_scalar("1", 17, &stamp));
    write_sheet_col_v2_sub17(&mut w, 43.0, None);
    // (11) n_rows = 6, each row_h = 7.0 (1050.0 world units)
    w.write_string(&encode_cipher_scalar("6", 17, &stamp));
    for _ in 0..6 {
        write_sheet_row_v2_sub17(&mut w, 0, 7.0);
    }
    // (13) n_merged = 0
    w.write_string(&encode_cipher_scalar("0", 17, &stamp));

    // Helper for a cell with optional style override
    let write_cell = |w: &mut BitWriter, text: &str, style_override: Option<u64>| {
        w.write_rc(3);
        w.write_rc(17);
        w.write_string(&encode_cipher_scalar("0", 17, ""));
        write_sheet_cell_attr_v3_sub17(w, style_override, None, None, None, None);
        w.write_string(text);
        w.push_handle(0);
    };

    // Row 0: 19-char mixed CJK + ASCII parens exceeding avail_w = 6150 at base_wf = 0.80
    write_cell(&mut w, "穿低压流体输送用焊接钢管(钢导管)敷设", None);
    // Row 1: 12-char digits + ℃ + Hanzi where 1.0 em CJK advance exceeds avail_w = 6150
    write_cell(&mut w, "280℃动作的常闭防烟阀", None);
    // Row 2: short 2-char label (must stay at base_wf = 0.80, never stretched)
    write_cell(&mut w, "弯通", None);
    // Row 3: multi-line cell (short line 1 keeps 0.80 while long line 2 compresses independently)
    write_cell(&mut w, "短标\\P穿低压流体输送用焊接钢管(钢导管)敷设", None);
    // Row 4: ultra-long 28-char CJK cell (requires CJK min_wf floor 0.20 < 0.35)
    write_cell(
        &mut w,
        "消防排烟风管耐火极限一小时镀锌钢板防烟防火阀联动控制装置",
        None,
    );
    // Row 5: TrueType SimHei cell with 16 ASCII chars (style_meta propagates SimHei -> 0.5 em ASCII -> keeps 0.80!)
    write_cell(&mut w, "C-01-10-2, 200X1", Some(0x204F));

    // (16) default_row_h = 7.0
    w.write_string(&encode_cipher_scalar("7.0", 17, &stamp));
    // (17) corner_mode = 1 (TopLeft)
    w.write_string(&encode_cipher_scalar("1", 17, &stamp));
    // (18) ins_pt = [0, 6300, 0] -> wire permuted (y, z, x)
    w.write_3bd([6300.0, 0.0, 0.0]);
    // (19) rot_rad = 0.0
    w.write_string(&encode_cipher_scalar("0.0", 17, &stamp));
    // (20) table_auto_mode = 0
    w.write_string(&encode_cipher_scalar("0", 17, &stamp));

    let mut sheet_ent = wrap_custom(w.finish(AecClassKind::Sheet));
    sheet_ent.common.handle = 0x2401;
    doc.layouts.push(CadLayout {
        name: "Model".to_string(),
        block_name: "*Model_Space".to_string(),
        is_paper: false,
        tab_order: 0,
        entities: vec![sheet_ent],
    });

    expand_document_custom_entities(&mut doc);

    // Sheet text handle must be recorded in em_height_text_handles so TrueType cells use 1.0 em!
    assert!(
        doc.em_height_text_handles.contains(&0x2401),
        "AecClassKind::Sheet text handles must be registered in em_height_text_handles"
    );

    let find_wf = |needle: &str| -> f64 {
        doc.layouts[0]
            .entities
            .iter()
            .find_map(|e| match &e.kind {
                CadEntityKind::Text {
                    raw_text,
                    width_factor,
                    ..
                } if raw_text == needle => Some(*width_factor),
                _ => None,
            })
            .unwrap_or_else(|| panic!("expected cell text {needle:?}"))
    };

    // Row 0 (19-char mixed CJK + parens): must compress strictly below 0.46 (not 0.539!)
    let wf_row0 = find_wf("穿低压流体输送用焊接钢管(钢导管)敷设");
    assert!(
        (0.43..=0.465).contains(&wf_row0),
        "19-char CJK+parens cell must compress to ~0.45 to fit avail_w=6150, got {wf_row0:.4}"
    );

    // Row 1 (12-char 280℃ + 8 Hanzi): must compress strictly below 0.76 (previously stayed at 0.80!)
    let wf_row1 = find_wf("280℃动作的常闭防烟阀");
    assert!(
        (0.68..=0.75).contains(&wf_row1),
        "12-char 280℃+Hanzi cell must compress to ~0.72 to fit avail_w=6150, got {wf_row1:.4}"
    );

    // Row 2 (2-char short label): never stretched above base_wf = 0.80
    let wf_short = find_wf("弯通");
    assert!(
        (wf_short - 0.80).abs() < 1e-6,
        "short cell must retain base_wf = 0.80, got {wf_short:.4}"
    );

    // Row 3 (multi-line): short line 1 keeps 0.80 independently of long line 2
    let wf_ml_short = find_wf("短标");
    assert!(
        (wf_ml_short - 0.80).abs() < 1e-6,
        "short line in multi-line cell must keep base_wf = 0.80 independently, got {wf_ml_short:.4}"
    );

    // Row 4 (28-char CJK): compresses below 0.35 down to ~0.293 using 0.20 CJK floor
    let wf_ultra = find_wf("消防排烟风管耐火极限一小时镀锌钢板防烟防火阀联动控制装置");
    assert!(
        (0.20..=0.31).contains(&wf_ultra),
        "28-char CJK cell must use 0.20 CJK min_wf floor (~0.293), got {wf_ultra:.4}"
    );

    // Row 5 (TrueType SimHei 16 ASCII chars): half-width 0.5 em * 16 * 750 * 0.8 = 4800 <= 6150 -> keeps 0.80!
    let wf_tt_ascii = find_wf("C-01-10-2, 200X1");
    assert!(
        (wf_tt_ascii - 0.80).abs() < 1e-6,
        "TrueType SimHei 16-char ASCII cell (4800 <= 6150) must stay at base_wf = 0.80 via snapshot_doc.style_meta, got {wf_tt_ascii:.4}"
    );
}

#[test]
fn r24_codex_arial_wide_chars_oblique_overhang_and_block_text_em_height_isolation() {
    let mut doc = CadDocument::new("dwg");
    doc.header.codepage = "ANSI_936".to_string();
    doc.blocks.insert(
        "SymBlk".to_string(),
        xcad_dwg_sandbox::CadBlock {
            name: "SymBlk".to_string(),
            base_pt: [0.0, 0.0, 0.0],
            entities: vec![
                CadEntity {
                    common: CadEntityCommon::default(),
                    kind: CadEntityKind::Line {
                        start: [0.0, 0.0, 0.0],
                        end: [100.0, 0.0, 0.0],
                    },
                },
                CadEntity {
                    common: CadEntityCommon::default(),
                    kind: CadEntityKind::Text {
                        ins_pt: [50.0, 25.0, 0.0],
                        align_pt: [50.0, 25.0],
                        height: 10.0,
                        rotation_rad: 0.0,
                        width_factor: 0.8,
                        oblique_rad: 0.0,
                        horiz_align: 1,
                        vert_align: 2,
                        style: "ARIAL_TT".to_string(),
                        raw_text: "$TEXT$".to_string(),
                    },
                },
            ],
        },
    );
    doc.block_handle_names.insert(0x881, "SymBlk".to_string());

    // Style 0x2050: Arial TrueType (proportional ASCII: 'W'=0.842, 'M'=0.770, '%'=0.880)
    doc.styles.push(xcad_dwg_sandbox::CadTextStyle {
        name: "ARIAL_TT".to_string(),
        font_file: "arial.ttf".to_string(),
        bigfont_file: String::new(),
        width_factor: 0.80,
        oblique_rad: 0.0,
    });
    doc.style_handle_names
        .insert(0x2050, "ARIAL_TT".to_string());
    // Style 0x2051: Oblique +20 deg SIMPLEX+HZTXT
    doc.styles.push(xcad_dwg_sandbox::CadTextStyle {
        name: "OBLIQUE_HZ".to_string(),
        font_file: "SIMPLEX".to_string(),
        bigfont_file: "HZTXT".to_string(),
        width_factor: 0.80,
        oblique_rad: 20.0_f64.to_radians(),
    });
    doc.style_handle_names
        .insert(0x2051, "OBLIQUE_HZ".to_string());

    let stamp = String::new();
    let mut w = BitWriter::new(23, "ANSI_936");
    w.write_rc(10);
    w.write_rc(17);
    w.write_string(&stamp);
    w.write_string(&encode_cipher_scalar("150.0", 17, &stamp));
    w.write_string(&encode_cipher_scalar("0.0", 17, &stamp));
    w.write_string(&encode_cipher_scalar("0", 17, &stamp));
    w.write_bl(0);
    w.write_string("TDBXDATAMAP_BLOCK_BEGIN_");
    w.write_string("TDBXDATAMAP_BLOCK_END_");
    w.write_string("SHEET");
    w.write_string(&encode_cipher_scalar("0", 17, &stamp));

    w.write_rc(5);
    write_sheet_cell_attr_v3_sub17(
        &mut w,
        Some(0x2050),
        Some(7),
        Some(5),
        Some(0.20),
        Some(5.0),
    );
    write_sheet_line_style_v2_sub17(&mut w, 1);
    write_sheet_line_style_v2_sub17(&mut w, 1);
    write_sheet_line_style_v2_sub17(&mut w, 1);
    write_sheet_row_v2_sub17(&mut w, 0, 7.0);
    write_sheet_cell_v3_sub17(&mut w, false, 0, "", 0, None);
    w.write_rc(2);
    w.write_rc(17);
    w.write_string(&encode_cipher_scalar("0", 17, ""));

    w.write_rc(17);
    // 1 col: w = 43 * 150 = 6450 (pad = 150, avail_w = 6150, center_x = 3225)
    w.write_string(&encode_cipher_scalar("1", 17, &stamp));
    write_sheet_col_v2_sub17(&mut w, 43.0, None);
    w.write_string(&encode_cipher_scalar("3", 17, &stamp));
    for _ in 0..3 {
        write_sheet_row_v2_sub17(&mut w, 0, 7.0);
    }
    w.write_string(&encode_cipher_scalar("0", 17, &stamp));

    let write_cell = |w: &mut BitWriter, text: &str, style_ov: Option<u64>, blk_h: u64| {
        w.write_rc(3);
        w.write_rc(17);
        w.write_string(&encode_cipher_scalar("0", 17, ""));
        write_sheet_cell_attr_v3_sub17(w, style_ov, None, None, None, None);
        w.write_string(text);
        w.push_handle(blk_h);
    };

    // Row 0: 16-char Arial wide uppercase ("WWWWWW-100%-MMMM" -> true norm_adv = 11.223 -> est_w = 6733.8 > 6150;
    //        flat 0.62 would wrongly give 5952.0 <= 6150 and skip compression!)
    write_cell(&mut w, "WWWWWW-100%-MMMM", Some(0x2050), 0);
    // Row 1: Oblique +20 deg centered cell (shear = tan(20 deg) = 0.36397, overhang = 272.98 -> anchor_x shifts left by ~136.49!)
    write_cell(
        &mut w,
        "穿低压流体输送用焊接钢管(钢导管)敷设",
        Some(0x2051),
        0,
    );
    // Row 2: Embedded symbol block cell whose copied Text must NOT be added to em_height_text_handles!
    write_cell(&mut w, "^B{BLOCK=SymBlk;FLAG=0}{$TEXT$=SYM99}", None, 0x881);

    w.write_string(&encode_cipher_scalar("7.0", 17, &stamp));
    w.write_string(&encode_cipher_scalar("1", 17, &stamp));
    w.write_3bd([3150.0, 0.0, 0.0]);
    w.write_string(&encode_cipher_scalar("0.0", 17, &stamp));
    w.write_string(&encode_cipher_scalar("0", 17, &stamp));

    let mut sheet_ent = wrap_custom(w.finish(AecClassKind::Sheet));
    sheet_ent.common.handle = 0x2402;
    doc.layouts.push(CadLayout {
        name: "Model".to_string(),
        block_name: "*Model_Space".to_string(),
        is_paper: false,
        tab_order: 0,
        entities: vec![sheet_ent],
    });

    expand_document_custom_entities(&mut doc);

    // 1. Arial wide uppercase cell must compress to ~0.731 (flat 0.62 would wrongly keep 0.80!).
    let arial_wf = doc.layouts[0]
        .entities
        .iter()
        .find_map(|e| match &e.kind {
            CadEntityKind::Text {
                raw_text,
                width_factor,
                ..
            } if raw_text == "WWWWWW-100%-MMMM" => Some(*width_factor),
            _ => None,
        })
        .expect("Arial wide cell");
    assert!(
        (0.71..=0.75).contains(&arial_wf),
        "Arial 'WWWWWW-100%-MMMM' must use exact per-mille advances and compress to ~0.731, got {arial_wf:.4}"
    );

    // 2. Oblique +20 deg centered cell must shift anchor_x left by 0.5 * tan(20 deg) * 750 (~136.49).
    let (ob_x, ob_wf) = doc.layouts[0]
        .entities
        .iter()
        .find_map(|e| match &e.kind {
            CadEntityKind::Text {
                raw_text,
                align_pt,
                width_factor,
                ..
            } if raw_text == "穿低压流体输送用焊接钢管(钢导管)敷设" => {
                Some((align_pt[0], *width_factor))
            }
            _ => None,
        })
        .expect("oblique cell");
    let expected_shift = 0.5 * 20.0_f64.to_radians().tan() * 750.0;
    assert!(
        ((3225.0 - expected_shift) - ob_x).abs() < 1.0,
        "oblique +20 deg centered cell must shift anchor_x to {:.2}, got {ob_x:.2}",
        3225.0 - expected_shift
    );
    assert!(
        ob_wf < 0.44,
        "oblique +20 deg cell must shrink wf for shear overhang, got {ob_wf:.4}"
    );

    // 3. Direct emit_cell_text handle (0x2402) is in em_height_text_handles, while copied ^B{BLOCK=...}
    //    symbol Text ("SYM99") stays at handle == 0 and is NOT in em_height_text_handles!
    assert!(doc.em_height_text_handles.contains(&0x2402));
    let sym_handle = doc.layouts[0]
        .entities
        .iter()
        .find_map(|e| match &e.kind {
            CadEntityKind::Text { raw_text, .. } if raw_text == "SYM99" => Some(e.common.handle),
            _ => None,
        })
        .expect("copied symbol block Text SYM99");
    assert_eq!(
        sym_handle, 0,
        "copied symbol block Text must stay handle == 0"
    );
    assert!(
        !doc.em_height_text_handles.contains(&sym_handle),
        "copied symbol block Text must NOT be registered in em_height_text_handles"
    );
}

#[test]
fn r24_codex_round2_handleless_sheet_aectext_stability_and_scale_decor_bounds() {
    // 1. Handleless Sheet (handle == 0) followed by handleless AecText (handle == 0):
    //    - Sheet grid lines stay at handle == 0 (never bumped to 0x7FFF_...!).
    //    - Sheet emit_cell_text gets ephemeral 0x7FFE_... handle in em_height_text_handles.
    //    - Following handleless AecText STILL receives the exact first 0x7FFF_0000_0000_0001 handle!
    let mut doc = CadDocument::new("dwg");
    doc.header.codepage = "ANSI_936".to_string();
    doc.styles.push(xcad_dwg_sandbox::CadTextStyle {
        name: "ENG_OBL".to_string(),
        font_file: "tssdeng.shx".to_string(),
        bigfont_file: "hztxt.shx".to_string(),
        width_factor: 0.80,
        oblique_rad: 20.0_f64.to_radians(),
    });
    doc.style_handle_names.insert(0x2060, "ENG_OBL".to_string());

    let stamp = String::new();
    let mut w = BitWriter::new(23, "ANSI_936");
    w.write_rc(10);
    w.write_rc(17);
    w.write_string(&stamp);
    w.write_string(&encode_cipher_scalar("150.0", 17, &stamp));
    w.write_string(&encode_cipher_scalar("0.0", 17, &stamp));
    w.write_string(&encode_cipher_scalar("0", 17, &stamp));
    w.write_bl(0);
    w.write_string("TDBXDATAMAP_BLOCK_BEGIN_");
    w.write_string("TDBXDATAMAP_BLOCK_END_");
    w.write_string("SHEET");
    w.write_string(&encode_cipher_scalar("0", 17, &stamp));

    w.write_rc(5);
    write_sheet_cell_attr_v3_sub17(
        &mut w,
        Some(0x2060),
        Some(7),
        Some(5),
        Some(0.20),
        Some(5.0),
    );
    write_sheet_line_style_v2_sub17(&mut w, 1);
    write_sheet_line_style_v2_sub17(&mut w, 1);
    write_sheet_line_style_v2_sub17(&mut w, 1);
    write_sheet_row_v2_sub17(&mut w, 0, 7.0);
    write_sheet_cell_v3_sub17(&mut w, false, 0, "", 0, None);
    w.write_rc(2);
    w.write_rc(17);
    w.write_string(&encode_cipher_scalar("0", 17, ""));

    w.write_rc(17);
    w.write_string(&encode_cipher_scalar("1", 17, &stamp));
    write_sheet_col_v2_sub17(&mut w, 43.0, None);
    w.write_string(&encode_cipher_scalar("2", 17, &stamp));
    write_sheet_row_v2_sub17(&mut w, 0, 7.0);
    write_sheet_row_v2_sub17(&mut w, 0, 7.0);
    w.write_string(&encode_cipher_scalar("0", 17, &stamp));

    // Row 0: right-aligned (align=6) %%144 (1.25x height) oblique +20 deg text
    w.write_rc(3);
    w.write_rc(17);
    w.write_string(&encode_cipher_scalar("0", 17, ""));
    write_sheet_cell_attr_v3_sub17(&mut w, Some(0x2060), None, Some(6), None, None);
    w.write_string("%%144防烟防火阀%%145");
    w.push_handle(0);

    // Row 1: left-aligned (align=4) %%u underlined text (left overhang -0.15 * H = -112.5)
    w.write_rc(3);
    w.write_rc(17);
    w.write_string(&encode_cipher_scalar("0", 17, ""));
    write_sheet_cell_attr_v3_sub17(&mut w, Some(0x2060), None, Some(4), None, None);
    w.write_string("%%u下划线说明");
    w.push_handle(0);

    w.write_string(&encode_cipher_scalar("7.0", 17, &stamp));
    w.write_string(&encode_cipher_scalar("1", 17, &stamp));
    w.write_3bd([2100.0, 0.0, 0.0]);
    w.write_string(&encode_cipher_scalar("0.0", 17, &stamp));
    w.write_string(&encode_cipher_scalar("0", 17, &stamp));

    let mut sheet_ent = wrap_custom(w.finish(AecClassKind::Sheet));
    sheet_ent.common.handle = 0; // Handleless Sheet!

    // Handleless AecText placed right after handleless Sheet
    let mut aec_txt_ent = build_aec_text(100.0, 0, "AECTEXT_HANDLE_CHECK", 3.5, 0, false);
    aec_txt_ent.common.handle = 0;

    doc.layouts.push(CadLayout {
        name: "Model".to_string(),
        block_name: "*Model_Space".to_string(),
        is_paper: false,
        tab_order: 0,
        entities: vec![sheet_ent, aec_txt_ent],
    });

    expand_document_custom_entities(&mut doc);

    // Grid lines of handleless Sheet must stay handle == 0!
    let grid_line_handles: Vec<u64> = doc.layouts[0]
        .entities
        .iter()
        .filter_map(|e| match e.kind {
            CadEntityKind::Line { .. } => Some(e.common.handle),
            _ => None,
        })
        .collect();
    assert!(!grid_line_handles.is_empty());
    assert!(
        grid_line_handles.iter().all(|&h| h == 0),
        "handleless Sheet grid lines must keep handle == 0, got {grid_line_handles:?}"
    );

    // Following handleless AecText MUST still get exact first 0x7FFF_0000_0000_0001 handle!
    let aec_txt_handle = doc.layouts[0]
        .entities
        .iter()
        .find_map(|e| match &e.kind {
            CadEntityKind::Text { raw_text, .. } if raw_text == "AECTEXT_HANDLE_CHECK" => {
                Some(e.common.handle)
            }
            _ => None,
        })
        .expect("AecText entity");
    assert_eq!(
        aec_txt_handle, 0x7FFF_0000_0000_0001,
        "handleless Sheet must NOT shift next_em_synth_handle for subsequent AecText"
    );

    // Row 0 right-aligned %%144 (1.25x) oblique +20 deg text must shift anchor_x left by tan(20 deg) * 750 * 1.25 (~341.22)!
    let r0_x = doc.layouts[0]
        .entities
        .iter()
        .find_map(|e| match &e.kind {
            CadEntityKind::Text {
                raw_text, align_pt, ..
            } if raw_text == "%%144防烟防火阀%%145" => Some(align_pt[0]),
            _ => None,
        })
        .expect("Row 0 scaled oblique text");
    let expected_r0_x = 6300.0 - 20.0_f64.to_radians().tan() * 750.0 * 1.25;
    assert!(
        (r0_x - expected_r0_x).abs() < 1.0,
        "right-aligned %%144 oblique +20 deg text must pull anchor_x left to {expected_r0_x:.2}, got {r0_x:.2}"
    );

    // Row 1 left-aligned %%u underlined text must shift anchor_x right by 0.15 * 750 = 112.5 -> 262.5!
    let r1_x = doc.layouts[0]
        .entities
        .iter()
        .find_map(|e| match &e.kind {
            CadEntityKind::Text {
                raw_text, align_pt, ..
            } if raw_text == "%%u下划线说明" => Some(align_pt[0]),
            _ => None,
        })
        .expect("Row 1 underlined text");
    assert!(
        (r1_x - (150.0 + 0.15 * 750.0)).abs() < 1.0,
        "left-aligned %%u text must offset anchor_x right by 0.15 * H (262.5), got {r1_x:.2}"
    );
}

#[test]
fn r26_aec_mtext_baseline_align_10_to_12_and_exact_line_gap() {
    let build_mt = |handle: u64,
                    pos: [f64; 3],
                    rot: f64,
                    align_mode: u8,
                    ref_w: f64,
                    line_gap: f64|
     -> CadEntity {
        let mut w = BitWriter::new(23, "ANSI_1252");
        w.write_basic_header(100.0);
        w.write_rc(2); // text_ver = 2
        w.push_handle(0);
        w.write_string("Line0\\PLine1");
        w.write_3bd(pos);
        w.write_bd(3.5); // 3.5 * 100 = 350.0 world height
        w.write_bd(rot);
        w.write_rc(align_mode);
        w.write_rc(0);
        w.write_rc(1); // m_ver = 1
        w.write_bd(ref_w);
        w.write_bd(line_gap);
        let mut e = wrap_custom(w.finish(AecClassKind::AecMText));
        e.common.handle = handle;
        e
    };

    let mut doc = CadDocument::new("dwg");
    let m10 = build_mt(0x910, [100.0, 200.0, 0.0], 0.0, 10, 4000.0, 250.0);
    let m11 = build_mt(
        0x911,
        [500.0, 600.0, 0.0],
        std::f64::consts::FRAC_PI_2,
        11,
        4000.0,
        250.0,
    );
    let m12 = build_mt(0x912, [900.0, 200.0, 0.0], 0.0, 12, 4000.0, 0.0);
    let t11 = build_aec_text(100.0, 0, "SINGLE-BC", 3.5, 11, false);
    let t12 = build_aec_text(100.0, 0, "SINGLE-BR", 3.5, 12, false);

    doc.layouts.push(CadLayout {
        name: "Model".to_string(),
        block_name: "*Model_Space".to_string(),
        is_paper: false,
        tab_order: 0,
        entities: vec![m10, m11, m12, t11, t12],
    });
    expand_document_custom_entities(&mut doc);

    let ents = &doc.layouts[0].entities;
    assert_eq!(ents.len(), 5);

    // 1. align_mode=10 (Baseline-Left, rot=0) -> attachment=1, ins_pt shifted +350 in +Y, exact line_spacing step = 350+250 = 600.
    match &ents[0].kind {
        CadEntityKind::MText {
            ins_pt,
            attachment,
            height,
            ..
        } => {
            assert_eq!(*attachment, 1, "align_mode 10 must map to Top-Left (1)");
            assert!((height - 350.0).abs() < 1e-6);
            assert!((ins_pt[0] - 100.0).abs() < 1e-6);
            assert!(
                (ins_pt[1] - 550.0).abs() < 1e-6,
                "row-0 baseline anchor must shift +h perpendicular to 550.0, got {}",
                ins_pt[1]
            );
        }
        other => panic!("expected MText, got {other:?}"),
    }
    let ls = doc
        .mtext_line_spacing
        .get(&0x910)
        .expect("AecMText with line_gap > 0 must register exact CadMTextLineSpacing");
    assert_eq!(ls.style, 2, "line_gap must use Exact spacing (style=2)");
    let expected_step = 350.0 + 250.0;
    let computed_step = (5.0 / 3.0) * 350.0 * ls.factor;
    assert!(
        (computed_step - expected_step).abs() < 1e-6,
        "exact step must equal h + line_gap = {expected_step}, got {computed_step}"
    );

    // 2. align_mode=11 (Baseline-Center, rot=+90 deg) -> attachment=2, perp up = (-1, 0), ins_pt = [500-350, 600, 0].
    match &ents[1].kind {
        CadEntityKind::MText {
            ins_pt, attachment, ..
        } => {
            assert_eq!(*attachment, 2, "align_mode 11 must map to Top-Center (2)");
            assert!(
                (ins_pt[0] - 150.0).abs() < 1e-6 && (ins_pt[1] - 600.0).abs() < 1e-6,
                "rotated 90deg baseline anchor must shift (-h, 0) to (150, 600), got {ins_pt:?}"
            );
        }
        other => panic!("expected MText, got {other:?}"),
    }

    // 3. align_mode=12 (Baseline-Right, rot=0, line_gap=0) -> attachment=3, no line_spacing override.
    match &ents[2].kind {
        CadEntityKind::MText {
            ins_pt, attachment, ..
        } => {
            assert_eq!(*attachment, 3, "align_mode 12 must map to Top-Right (3)");
            assert!((ins_pt[0] - 900.0).abs() < 1e-6 && (ins_pt[1] - 550.0).abs() < 1e-6);
        }
        other => panic!("expected MText, got {other:?}"),
    }
    assert!(!doc.mtext_line_spacing.contains_key(&0x912));

    // 4. Single-line AecText align_mode=11 & 12 -> Baseline Center (1,0) & Baseline Right (2,0).
    assert!(matches!(
        &ents[3].kind,
        CadEntityKind::Text {
            horiz_align: 1,
            vert_align: 0,
            ..
        }
    ));
    assert!(matches!(
        &ents[4].kind,
        CadEntityKind::Text {
            horiz_align: 2,
            vert_align: 0,
            ..
        }
    ));
}

#[test]
fn r26_pipe_fitting_four_port_flange_ticks_and_five_port_riser_circle() {
    let build_pf = |ports: &[[f64; 3]]| -> CadEntity {
        let mut w = BitWriter::new(23, "ANSI_1252");
        w.write_basic_header(100.0); // paper_scale = 100 -> r_scale = 75.0
        for b in [1u8, 0, 1, 1, 6, 1, 0, 0] {
            w.write_rc(b);
        }
        w.write_bd(0.0);
        w.write_3bd([1000.0, 2000.0, 0.0]);
        if !ports.is_empty() {
            w.write_bl(ports.len() as i32);
            for &p in ports {
                w.write_3bd(p);
            }
        }
        wrap_custom(w.finish(AecClassKind::PipeFitting))
    };

    let doc = CadDocument::new("dwg");

    // 1. 4-port cross: 4 branch lines + 4 perpendicular flange ticks, 0 riser circles.
    let pf4 = build_pf(&[
        [1.0, 0.0, 0.0],
        [-1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        [0.0, -1.0, 0.0],
    ]);
    let out4 = expand_custom_entity(&pf4, &doc);
    let lines4 = out4
        .entities
        .iter()
        .filter(|e| matches!(e.kind, CadEntityKind::Line { .. }))
        .count();
    let circles4 = out4
        .entities
        .iter()
        .filter(|e| matches!(e.kind, CadEntityKind::Circle { .. }))
        .count();
    assert_eq!(
        lines4, 8,
        "4-port cross must emit 4 branches + 4 flange ticks"
    );
    assert_eq!(
        circles4, 0,
        "4-port horizontal cross must emit 0 riser circles"
    );

    // 2. 5-port cross + vertical riser (|dz| > 0.7): 4 branches + 4 flange ticks + 1 riser circle (r = 0.6 * 75 = 45.0).
    let pf5 = build_pf(&[
        [1.0, 0.0, 0.0],
        [-1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        [0.0, -1.0, 0.0],
        [0.0, 0.0, 1.0],
    ]);
    let out5 = expand_custom_entity(&pf5, &doc);
    let lines5 = out5
        .entities
        .iter()
        .filter(|e| matches!(e.kind, CadEntityKind::Line { .. }))
        .count();
    let circles5: Vec<f64> = out5
        .entities
        .iter()
        .filter_map(|e| match e.kind {
            CadEntityKind::Circle { center, radius } => {
                assert!((center[0] - 1000.0).abs() < 1e-6 && (center[1] - 2000.0).abs() < 1e-6);
                Some(radius)
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        lines5, 8,
        "5-port fitting must emit 4 branches + 4 flange ticks"
    );
    assert_eq!(
        circles5.len(),
        1,
        "5th vertical riser port must emit 1 riser circle"
    );
    assert!(
        (circles5[0] - 0.6 * 75.0).abs() < 1e-6,
        "riser circle radius must be 0.6 * r_scale (45.0), got {}",
        circles5[0]
    );

    // 3. Compact 22-bit 2-port elbow payload (`BL(2)` + 2x `3BD` unit vectors = 22 bits < 32 bits)
    //    must parse cleanly into 2 branch lines instead of falling back to 3-primitive crosshair.
    let pf2 = build_pf(&[[1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]);
    let out2 = expand_custom_entity(&pf2, &doc);
    let lines2 = out2
        .entities
        .iter()
        .filter(|e| matches!(e.kind, CadEntityKind::Line { .. }))
        .count();
    let circles2 = out2
        .entities
        .iter()
        .filter(|e| matches!(e.kind, CadEntityKind::Circle { .. }))
        .count();
    assert_eq!(
        lines2, 2,
        "compact 22-bit 2-port fitting must emit 2 branch lines"
    );
    assert_eq!(
        circles2, 0,
        "compact 2-port horizontal elbow must emit 0 riser circles"
    );
}

#[test]
fn r26_aec_mtext_paper_scaled_ref_w_line_gap_wipeout_and_large_gap() {
    let build_mt = |handle: u64,
                    pos: [f64; 3],
                    height: f64,
                    align_mode: u8,
                    mask_flags: u8,
                    ref_w: f64,
                    line_gap: f64,
                    text: &str|
     -> CadEntity {
        let mut w = BitWriter::new(23, "ANSI_1252");
        w.write_basic_header(100.0);
        w.write_rc(2);
        w.push_handle(0);
        w.write_string(text);
        w.write_3bd(pos);
        w.write_bd(height);
        w.write_bd(0.0);
        w.write_rc(align_mode);
        w.write_rc(mask_flags);
        w.write_rc(1);
        w.write_bd(ref_w);
        w.write_bd(line_gap);
        let mut e = wrap_custom(w.finish(AecClassKind::AecMText));
        e.common.handle = handle;
        e
    };

    let mut doc = CadDocument::new("dwg");
    // 1. Paper-unit ref_w=60.0 & line_gap=1.5 with height=3.0, unit_scale=100 -> h=300, rect_w=6000, gap=150, wipeout downward!
    let m_paper = build_mt(
        0x920,
        [100.0, 200.0, 0.0],
        3.0,
        10,
        1,
        60.0,
        1.5,
        "第一行说明\\P第二行说明",
    );
    // 2. Large exact world-unit line_gap=3500 (10*h) with h=350 -> factor=6.6 must NOT clamp to 4.0!
    let m_large_gap = build_mt(
        0x921,
        [100.0, 2000.0, 0.0],
        3.5,
        1,
        0,
        4000.0,
        3500.0,
        "Top\\PBottom",
    );

    doc.layouts.push(CadLayout {
        name: "Model".to_string(),
        block_name: "*Model_Space".to_string(),
        is_paper: false,
        tab_order: 0,
        entities: vec![m_paper, m_large_gap],
    });
    expand_document_custom_entities(&mut doc);

    let ents = &doc.layouts[0].entities;
    assert_eq!(ents.len(), 3, "1 wipeout + 2 MText entities");

    // Check downward-aligned wipeout around ins_pt=(100, 500) with width=6000, est_h=750 -> X=[100..6100], Y=[-250..500].
    match &ents[0].kind {
        CadEntityKind::Wipeout { boundary, .. } => {
            let min_x = boundary.iter().map(|p| p[0]).fold(f64::INFINITY, f64::min);
            let max_x = boundary
                .iter()
                .map(|p| p[0])
                .fold(f64::NEG_INFINITY, f64::max);
            let min_y = boundary.iter().map(|p| p[1]).fold(f64::INFINITY, f64::min);
            let max_y = boundary
                .iter()
                .map(|p| p[1])
                .fold(f64::NEG_INFINITY, f64::max);
            assert!(
                (min_x - 100.0).abs() < 1e-3 && (max_x - 6100.0).abs() < 1e-3,
                "wipeout X must match scaled rect_w [100..6100], got [{min_x}..{max_x}]"
            );
            assert!(
                (min_y - (-250.0)).abs() < 1e-3 && (max_y - 500.0).abs() < 1e-3,
                "wipeout Y must grow downward from ins_pt [-250..500], got [{min_y}..{max_y}]"
            );
        }
        other => panic!("expected Wipeout, got {other:?}"),
    }

    // Check scaled rect_width = 6000.0 (not 60.0!) and paper-scaled line_gap = 150.0 (step = 450.0).
    match &ents[1].kind {
        CadEntityKind::MText {
            rect_width, height, ..
        } => {
            assert!((*height - 300.0).abs() < 1e-6);
            assert!(
                (*rect_width - 6000.0).abs() < 1e-6,
                "paper-unit ref_w=60 must scale by paper_scale=100 to 6000, got {rect_width}"
            );
        }
        other => panic!("expected MText, got {other:?}"),
    }
    let ls_paper = doc
        .mtext_line_spacing
        .get(&0x920)
        .expect("paper line_gap spacing");
    let step_paper = (5.0 / 3.0) * 300.0 * ls_paper.factor;
    assert!(
        (step_paper - 450.0).abs() < 1e-4,
        "paper-scaled step must be 300 + 150 = 450, got {step_paper}"
    );

    // Check large exact gap: h=350, gap=3500 -> step = 3850.0 (unclamped!).
    let ls_large = doc
        .mtext_line_spacing
        .get(&0x921)
        .expect("large line_gap spacing");
    let step_large = (5.0 / 3.0) * 350.0 * ls_large.factor;
    assert!(
        (step_large - 3850.0).abs() < 1e-3,
        "large exact gap must preserve 350 + 3500 = 3850 without 4.0 clamp, got {step_large}"
    );
}
