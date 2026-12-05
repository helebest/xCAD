//! Single allowlisted registry mapping external DXF `CLASSES` record names
//! to xCAD architectural and MEP entity kinds.

/// Normalized xCAD architectural & MEP custom entity family.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AecClassKind {
    Wall,
    CurtainWall,
    Opening,
    GroupOpening,
    CornerWindow,
    BandWindow,
    Column,
    Slab,
    Space,
    AxisLabel,
    Dimension2,
    Dimension,
    Elevation,
    DrawingIndex,
    Cut,
    Rupture,
    SymbSection,
    IndexPointer,
    AutoStair,
    RectStair,
    ArcStair,
    LineStair,
    MultiStair,
    Handrail,
    PathArray,
    NorthThumb,
    Apron,
    AecText,
    AecMText,
    BlockInsert,
    MultiLeader,
    Sheet,
    DrawingName,
    Arrow,
    HvacDuct,
    VentPipe,
    DuctElbow,
    DuctTapered,
    HvacFitting,
    Pipe,
    DoubleLinePipe,
    PipeFitting,
    PipeValve,
    Equipment,
    CableTray,
    EFitting,
}

impl AecClassKind {
    /// Resolves an external DXF `CLASSES` record name (case-insensitive) to an `AecClassKind`.
    #[must_use]
    pub fn from_dxf_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_uppercase().as_str() {
            "TCH_WALL" => Some(Self::Wall),
            "TCH_CURTAIN_WALL" => Some(Self::CurtainWall),
            "TCH_OPENING" | "TCH_COMMON_OPENING" => Some(Self::Opening),
            "TCH_GROUP_OPENING" => Some(Self::GroupOpening),
            "TCH_CORNER_WINDOW" => Some(Self::CornerWindow),
            "TCH_BAND_WINDOW" => Some(Self::BandWindow),
            "TCH_COLUMN" => Some(Self::Column),
            "TCH_SLAB" => Some(Self::Slab),
            "TCH_SPACE" => Some(Self::Space),
            "TCH_AXIS_LABEL" => Some(Self::AxisLabel),
            "TCH_DIMENSION2" => Some(Self::Dimension2),
            "TCH_DIMENSION" => Some(Self::Dimension),
            "TCH_ELEVATION" => Some(Self::Elevation),
            "TCH_DRAWINGINDEX" => Some(Self::DrawingIndex),
            "TCH_CUT" => Some(Self::Cut),
            "TCH_RUPTURE" => Some(Self::Rupture),
            "TCH_SYMB_SECTION" => Some(Self::SymbSection),
            "TCH_INDEXPOINTER" => Some(Self::IndexPointer),
            "TCH_AUTOSTAIR" => Some(Self::AutoStair),
            "TCH_RECTSTAIR" => Some(Self::RectStair),
            "TCH_ARCSTAIR" => Some(Self::ArcStair),
            "TCH_LINESTAIR" => Some(Self::LineStair),
            "TCH_MULTISTAIR" => Some(Self::MultiStair),
            "TCH_HANDRAIL" => Some(Self::Handrail),
            "TCH_PATH_ARRAY" => Some(Self::PathArray),
            "TCH_NORTHTHUMB" => Some(Self::NorthThumb),
            "TCH_APRON" => Some(Self::Apron),
            "TCH_TEXT" => Some(Self::AecText),
            "TCH_MTEXT" => Some(Self::AecMText),
            "TCH_BLOCK_INSERT" => Some(Self::BlockInsert),
            "TCH_MULTILEADER" => Some(Self::MultiLeader),
            "TCH_SHEET" => Some(Self::Sheet),
            "TCH_DRAWINGNAME" => Some(Self::DrawingName),
            "TCH_ARROW" => Some(Self::Arrow),
            "TCH_DBHVACDUCT" => Some(Self::HvacDuct),
            "TCH_VENTPIPE" => Some(Self::VentPipe),
            "TCH_DUCTELBOW" => Some(Self::DuctElbow),
            "TCH_DUCTTAPERED" => Some(Self::DuctTapered),
            "TCH_DBHFITTING" => Some(Self::HvacFitting),
            "TCH_PIPE" => Some(Self::Pipe),
            "TCH_DOUBLELINEPIPE" => Some(Self::DoubleLinePipe),
            "TCH_PIPEFITTING" => Some(Self::PipeFitting),
            "TCH_PIPEVALVE" => Some(Self::PipeValve),
            "TCH_EQUIPMENT" => Some(Self::Equipment),
            "TCH_CABLETRY" => Some(Self::CableTray),
            "TCH_EFITTING" => Some(Self::EFitting),
            _ => None,
        }
    }

    /// Returns the canonical external DXF `CLASSES` record name for this class kind.
    #[must_use]
    pub const fn canonical_dxf_name(self) -> &'static str {
        match self {
            Self::Wall => "TCH_WALL",
            Self::CurtainWall => "TCH_CURTAIN_WALL",
            Self::Opening => "TCH_OPENING",
            Self::GroupOpening => "TCH_GROUP_OPENING",
            Self::CornerWindow => "TCH_CORNER_WINDOW",
            Self::BandWindow => "TCH_BAND_WINDOW",
            Self::Column => "TCH_COLUMN",
            Self::Slab => "TCH_SLAB",
            Self::Space => "TCH_SPACE",
            Self::AxisLabel => "TCH_AXIS_LABEL",
            Self::Dimension2 => "TCH_DIMENSION2",
            Self::Dimension => "TCH_DIMENSION",
            Self::Elevation => "TCH_ELEVATION",
            Self::DrawingIndex => "TCH_DRAWINGINDEX",
            Self::Cut => "TCH_CUT",
            Self::Rupture => "TCH_RUPTURE",
            Self::SymbSection => "TCH_SYMB_SECTION",
            Self::IndexPointer => "TCH_INDEXPOINTER",
            Self::AutoStair => "TCH_AUTOSTAIR",
            Self::RectStair => "TCH_RECTSTAIR",
            Self::ArcStair => "TCH_ARCSTAIR",
            Self::LineStair => "TCH_LINESTAIR",
            Self::MultiStair => "TCH_MULTISTAIR",
            Self::Handrail => "TCH_HANDRAIL",
            Self::PathArray => "TCH_PATH_ARRAY",
            Self::NorthThumb => "TCH_NORTHTHUMB",
            Self::Apron => "TCH_APRON",
            Self::AecText => "TCH_TEXT",
            Self::AecMText => "TCH_MTEXT",
            Self::BlockInsert => "TCH_BLOCK_INSERT",
            Self::MultiLeader => "TCH_MULTILEADER",
            Self::Sheet => "TCH_SHEET",
            Self::DrawingName => "TCH_DRAWINGNAME",
            Self::Arrow => "TCH_ARROW",
            Self::HvacDuct => "TCH_DBHVACDUCT",
            Self::VentPipe => "TCH_VENTPIPE",
            Self::DuctElbow => "TCH_DUCTELBOW",
            Self::DuctTapered => "TCH_DUCTTAPERED",
            Self::HvacFitting => "TCH_DBHFITTING",
            Self::Pipe => "TCH_PIPE",
            Self::DoubleLinePipe => "TCH_DOUBLELINEPIPE",
            Self::PipeFitting => "TCH_PIPEFITTING",
            Self::PipeValve => "TCH_PIPEVALVE",
            Self::Equipment => "TCH_EQUIPMENT",
            Self::CableTray => "TCH_CABLETRY",
            Self::EFitting => "TCH_EFITTING",
        }
    }

    /// Returns all supported `AecClassKind` variants.
    #[must_use]
    pub const fn all_variants() -> &'static [Self] {
        &[
            Self::Wall,
            Self::CurtainWall,
            Self::Opening,
            Self::GroupOpening,
            Self::CornerWindow,
            Self::BandWindow,
            Self::Column,
            Self::Slab,
            Self::Space,
            Self::AxisLabel,
            Self::Dimension2,
            Self::Dimension,
            Self::Elevation,
            Self::DrawingIndex,
            Self::Cut,
            Self::Rupture,
            Self::SymbSection,
            Self::IndexPointer,
            Self::AutoStair,
            Self::RectStair,
            Self::ArcStair,
            Self::LineStair,
            Self::MultiStair,
            Self::Handrail,
            Self::PathArray,
            Self::NorthThumb,
            Self::Apron,
            Self::AecText,
            Self::AecMText,
            Self::BlockInsert,
            Self::MultiLeader,
            Self::Sheet,
            Self::DrawingName,
            Self::Arrow,
            Self::HvacDuct,
            Self::VentPipe,
            Self::DuctElbow,
            Self::DuctTapered,
            Self::HvacFitting,
            Self::Pipe,
            Self::DoubleLinePipe,
            Self::PipeFitting,
            Self::PipeValve,
            Self::Equipment,
            Self::CableTray,
            Self::EFitting,
        ]
    }

    /// Returns `true` for MEP (HVAC, piping, electrical cable tray) classes.
    #[must_use]
    pub const fn is_mep(self) -> bool {
        matches!(
            self,
            Self::HvacDuct
                | Self::VentPipe
                | Self::DuctElbow
                | Self::DuctTapered
                | Self::HvacFitting
                | Self::Pipe
                | Self::DoubleLinePipe
                | Self::PipeFitting
                | Self::PipeValve
                | Self::Equipment
                | Self::CableTray
                | Self::EFitting
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_maps_all_34_external_dxf_class_names_and_rejects_unknown() {
        let cases = [
            ("TCH_WALL", AecClassKind::Wall),
            ("TCH_CURTAIN_WALL", AecClassKind::CurtainWall),
            ("TCH_OPENING", AecClassKind::Opening),
            ("TCH_COMMON_OPENING", AecClassKind::Opening),
            ("TCH_GROUP_OPENING", AecClassKind::GroupOpening),
            ("TCH_CORNER_WINDOW", AecClassKind::CornerWindow),
            ("TCH_BAND_WINDOW", AecClassKind::BandWindow),
            ("TCH_COLUMN", AecClassKind::Column),
            ("TCH_SLAB", AecClassKind::Slab),
            ("TCH_AXIS_LABEL", AecClassKind::AxisLabel),
            ("TCH_DIMENSION2", AecClassKind::Dimension2),
            ("TCH_DIMENSION", AecClassKind::Dimension),
            ("TCH_ELEVATION", AecClassKind::Elevation),
            ("TCH_DRAWINGINDEX", AecClassKind::DrawingIndex),
            ("TCH_CUT", AecClassKind::Cut),
            ("TCH_RUPTURE", AecClassKind::Rupture),
            ("TCH_SYMB_SECTION", AecClassKind::SymbSection),
            ("TCH_INDEXPOINTER", AecClassKind::IndexPointer),
            ("TCH_AUTOSTAIR", AecClassKind::AutoStair),
            ("TCH_RECTSTAIR", AecClassKind::RectStair),
            ("TCH_ARCSTAIR", AecClassKind::ArcStair),
            ("TCH_LINESTAIR", AecClassKind::LineStair),
            ("TCH_TEXT", AecClassKind::AecText),
            ("TCH_MTEXT", AecClassKind::AecMText),
            ("TCH_BLOCK_INSERT", AecClassKind::BlockInsert),
            ("TCH_MULTILEADER", AecClassKind::MultiLeader),
            ("TCH_DBHVACDUCT", AecClassKind::HvacDuct),
            ("TCH_VENTPIPE", AecClassKind::VentPipe),
            ("TCH_DUCTELBOW", AecClassKind::DuctElbow),
            ("TCH_DUCTTAPERED", AecClassKind::DuctTapered),
            ("TCH_DBHFITTING", AecClassKind::HvacFitting),
            ("TCH_PIPE", AecClassKind::Pipe),
            ("TCH_DOUBLELINEPIPE", AecClassKind::DoubleLinePipe),
            ("TCH_CABLETRY", AecClassKind::CableTray),
        ];

        assert_eq!(cases.len(), 34);
        for (raw, expected) in cases {
            assert_eq!(AecClassKind::from_dxf_name(raw), Some(expected));
            assert_eq!(
                AecClassKind::from_dxf_name(&format!("  {}  ", raw.to_ascii_lowercase())),
                Some(expected)
            );
        }

        for &kind in AecClassKind::all_variants() {
            assert_eq!(
                AecClassKind::from_dxf_name(kind.canonical_dxf_name()),
                Some(kind)
            );
        }
        assert_eq!(AecClassKind::from_dxf_name("XCAD_UNKNOWN_CLASS"), None);
    }
}
