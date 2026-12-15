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

/// Functional grouping of the 54 standard non-obfuscated ODA AEC/MEP custom classes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StandardAecGroup {
    /// Core architectural classes (13).
    CoreArch,
    /// Core MEP classes (7).
    CoreMep,
    /// Expanded standalone architectural classes (9).
    ExtArchG1,
    /// Expanded dual-mode MEP classes (6).
    ExtMepG1,
    /// Shared-kernel derived architectural classes (8).
    DerivedArchG2,
    /// Shared-kernel derived MEP classes (4).
    DerivedMepG2,
    /// Non-graphical dictionary, metadata, or abstract base shells (7).
    NonGraphicalShellG3,
}

/// Normalized domain classification for the 54 standard non-obfuscated ODA AEC/MEP classes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StandardAecClassKind {
    // Core Arch (13)
    Arrow,
    Wall,
    Opening,
    Column,
    AxisLabel,
    SymbElevation,
    Text,
    MText,
    MultiLeader,
    Dimension,
    Sheet,
    Space,
    DrawingName,
    // Core MEP (7)
    PlumbingFitting,
    PlumbingPipe,
    HvacDuct,
    HvacDuctFitting,
    HvacDuctFlange,
    HvacPipeFitting,
    HvacLabel,
    // G1 Standalone Arch (9)
    BlockInsert,
    DrawingIndex,
    RectStair,
    CutLine,
    IndexPointer,
    LineStair,
    SectionMark,
    PromptSymbol,
    NorthThumb,
    // G1 Dual-Mode MEP (6)
    HvacDuctValve,
    HvacTerminal,
    HvacWaterEquipment,
    PlumbingEquipment,
    PlumbingValve,
    HvacAxialFan,
    // G2 Shared-Kernel Arch (8)
    CircleWall,
    PolyWall,
    SectWall,
    SectSlab,
    SectBeam,
    ArcStair,
    CurveStair,
    LockedInsert,
    // G2 Shared-Kernel MEP (4)
    MepPipeFlange,
    HvacFlange,
    PlumbingPipeFlange,
    HvacValve,
    // G3 Non-Graphical / Metadata / Abstract Base Shells (7)
    ObjectDict,
    SettingDict,
    MaterialDict,
    FloorDef,
    HvacAuxiliaryGraph,
    MepPipeEquipmentBase,
    MepPipeNodeBase,
}

impl StandardAecClassKind {
    /// All 54 supported standard non-obfuscated ODA AEC/MEP classes.
    pub const fn all_variants() -> &'static [Self] {
        &[
            // Core Arch (13)
            Self::Arrow,
            Self::Wall,
            Self::Opening,
            Self::Column,
            Self::AxisLabel,
            Self::SymbElevation,
            Self::Text,
            Self::MText,
            Self::MultiLeader,
            Self::Dimension,
            Self::Sheet,
            Self::Space,
            Self::DrawingName,
            // Core MEP (7)
            Self::PlumbingFitting,
            Self::PlumbingPipe,
            Self::HvacDuct,
            Self::HvacDuctFitting,
            Self::HvacDuctFlange,
            Self::HvacPipeFitting,
            Self::HvacLabel,
            // G1 Standalone Arch (9)
            Self::BlockInsert,
            Self::DrawingIndex,
            Self::RectStair,
            Self::CutLine,
            Self::IndexPointer,
            Self::LineStair,
            Self::SectionMark,
            Self::PromptSymbol,
            Self::NorthThumb,
            // G1 Dual-Mode MEP (6)
            Self::HvacDuctValve,
            Self::HvacTerminal,
            Self::HvacWaterEquipment,
            Self::PlumbingEquipment,
            Self::PlumbingValve,
            Self::HvacAxialFan,
            // G2 Shared-Kernel Arch (8)
            Self::CircleWall,
            Self::PolyWall,
            Self::SectWall,
            Self::SectSlab,
            Self::SectBeam,
            Self::ArcStair,
            Self::CurveStair,
            Self::LockedInsert,
            // G2 Shared-Kernel MEP (4)
            Self::MepPipeFlange,
            Self::HvacFlange,
            Self::PlumbingPipeFlange,
            Self::HvacValve,
            // G3 Non-Graphical Shells (7)
            Self::ObjectDict,
            Self::SettingDict,
            Self::MaterialDict,
            Self::FloorDef,
            Self::HvacAuxiliaryGraph,
            Self::MepPipeEquipmentBase,
            Self::MepPipeNodeBase,
        ]
    }

    /// Maps an external DXF class wire name (case-insensitive) to a `StandardAecClassKind`.
    pub fn from_dxf_name(raw: &str) -> Option<Self> {
        let upper = raw.trim().to_ascii_uppercase();
        match upper.as_str() {
            // Core Arch (13)
            "IAEC_ARROW" => Some(Self::Arrow),
            "IAEC_WALL" => Some(Self::Wall),
            "IAEC_OPENING" => Some(Self::Opening),
            "IAEC_COLUMN" => Some(Self::Column),
            "IAEC_AXIS_LABEL" => Some(Self::AxisLabel),
            "IAEC_SYMB_ELEVATION" => Some(Self::SymbElevation),
            "IAEC_TEXT" => Some(Self::Text),
            "IAEC_MTEXT" => Some(Self::MText),
            "IAEC_MULTI_LEADER" => Some(Self::MultiLeader),
            "IAEC_DIMENSION" => Some(Self::Dimension),
            "IAEC_SHEET" => Some(Self::Sheet),
            "IAEC_SPACE" => Some(Self::Space),
            "IAEC_DRAWING_NAME" => Some(Self::DrawingName),
            // Core MEP (7)
            "IWT_FITTING" => Some(Self::PlumbingFitting),
            "IWT_PIPE" => Some(Self::PlumbingPipe),
            "IHVAC_DUCT" => Some(Self::HvacDuct),
            "IHVAC_DUCTFITTING" => Some(Self::HvacDuctFitting),
            "IHVAC_DUCTFLANGE" => Some(Self::HvacDuctFlange),
            "IHVAC_PIPEFITTING" => Some(Self::HvacPipeFitting),
            "IHVAC_LABEL" => Some(Self::HvacLabel),
            // G1 Standalone Arch (9)
            "IAEC_INSERT" => Some(Self::BlockInsert),
            "IAEC_DRAWING_INDEX" => Some(Self::DrawingIndex),
            "IAEC_RECTSTAIR" => Some(Self::RectStair),
            "IAEC_CUT" => Some(Self::CutLine),
            "IAEC_INDEX_POINTER" => Some(Self::IndexPointer),
            "IAEC_LINESTAIR" => Some(Self::LineStair),
            "IAEC_SECTION" => Some(Self::SectionMark),
            "IAEC_PROMPT_SYMBOL" => Some(Self::PromptSymbol),
            "IAEC_NORTH_THUMB" => Some(Self::NorthThumb),
            // G1 Dual-Mode MEP (6)
            "IHVAC_DUCTVALVE" => Some(Self::HvacDuctValve),
            "IHVAC_TERMINAL" => Some(Self::HvacTerminal),
            "IHVAC_WTEQUIPMENT" => Some(Self::HvacWaterEquipment),
            "IWT_EQUIPMENT" => Some(Self::PlumbingEquipment),
            "IWT_VALVE" => Some(Self::PlumbingValve),
            "IHVAC_AXIALFAN" => Some(Self::HvacAxialFan),
            // G2 Shared-Kernel Arch (8)
            "IAEC_CIRCLE_WALL" => Some(Self::CircleWall),
            "IAEC_POLY_WALL" => Some(Self::PolyWall),
            "IAEC_SECT_WALL" => Some(Self::SectWall),
            "IAEC_SECT_SLAB" => Some(Self::SectSlab),
            "IAEC_SECT_BEAM" => Some(Self::SectBeam),
            "IAEC_ARCSTAIR" => Some(Self::ArcStair),
            "IAEC_CURVESTAIR" => Some(Self::CurveStair),
            "IAEC_LOCKED_INSERT" => Some(Self::LockedInsert),
            // G2 Shared-Kernel MEP (4)
            "IMEP_PIPE_FLANGE" => Some(Self::MepPipeFlange),
            "IHVAC_FLANGE" => Some(Self::HvacFlange),
            "IWT_PIPEFLANGE" => Some(Self::PlumbingPipeFlange),
            "IHVAC_VALVE" => Some(Self::HvacValve),
            // G3 Non-Graphical Shells (7)
            "IAEC_OBJECT" => Some(Self::ObjectDict),
            "IAEC_SETTING" => Some(Self::SettingDict),
            "IAEC_MATERIAL" => Some(Self::MaterialDict),
            "IAEC_FLOORDEF" => Some(Self::FloorDef),
            "IHVAC_AUXILIARYGRAPH" => Some(Self::HvacAuxiliaryGraph),
            "IMEP_PIPE_EQUIPMENT_BASE" => Some(Self::MepPipeEquipmentBase),
            "IMEP_PIPE_NODE_BASE" => Some(Self::MepPipeNodeBase),
            _ => None,
        }
    }

    /// Canonical wire DXF class name for synthetic round-trip testing and serialization.
    pub const fn canonical_std_dxf_name(self) -> &'static str {
        match self {
            // Core Arch (13)
            Self::Arrow => "IAEC_ARROW",
            Self::Wall => "IAEC_WALL",
            Self::Opening => "IAEC_OPENING",
            Self::Column => "IAEC_COLUMN",
            Self::AxisLabel => "IAEC_AXIS_LABEL",
            Self::SymbElevation => "IAEC_SYMB_ELEVATION",
            Self::Text => "IAEC_TEXT",
            Self::MText => "IAEC_MTEXT",
            Self::MultiLeader => "IAEC_MULTI_LEADER",
            Self::Dimension => "IAEC_DIMENSION",
            Self::Sheet => "IAEC_SHEET",
            Self::Space => "IAEC_SPACE",
            Self::DrawingName => "IAEC_DRAWING_NAME",
            // Core MEP (7)
            Self::PlumbingFitting => "IWT_FITTING",
            Self::PlumbingPipe => "IWT_PIPE",
            Self::HvacDuct => "IHVAC_DUCT",
            Self::HvacDuctFitting => "IHVAC_DUCTFITTING",
            Self::HvacDuctFlange => "IHVAC_DUCTFLANGE",
            Self::HvacPipeFitting => "IHVAC_PIPEFITTING",
            Self::HvacLabel => "IHVAC_LABEL",
            // G1 Standalone Arch (9)
            Self::BlockInsert => "IAEC_INSERT",
            Self::DrawingIndex => "IAEC_DRAWING_INDEX",
            Self::RectStair => "IAEC_RECTSTAIR",
            Self::CutLine => "IAEC_CUT",
            Self::IndexPointer => "IAEC_INDEX_POINTER",
            Self::LineStair => "IAEC_LINESTAIR",
            Self::SectionMark => "IAEC_SECTION",
            Self::PromptSymbol => "IAEC_PROMPT_SYMBOL",
            Self::NorthThumb => "IAEC_NORTH_THUMB",
            // G1 Dual-Mode MEP (6)
            Self::HvacDuctValve => "IHVAC_DUCTVALVE",
            Self::HvacTerminal => "IHVAC_TERMINAL",
            Self::HvacWaterEquipment => "IHVAC_WTEQUIPMENT",
            Self::PlumbingEquipment => "IWT_EQUIPMENT",
            Self::PlumbingValve => "IWT_VALVE",
            Self::HvacAxialFan => "IHVAC_AXIALFAN",
            // G2 Shared-Kernel Arch (8)
            Self::CircleWall => "IAEC_CIRCLE_WALL",
            Self::PolyWall => "IAEC_POLY_WALL",
            Self::SectWall => "IAEC_SECT_WALL",
            Self::SectSlab => "IAEC_SECT_SLAB",
            Self::SectBeam => "IAEC_SECT_BEAM",
            Self::ArcStair => "IAEC_ARCSTAIR",
            Self::CurveStair => "IAEC_CURVESTAIR",
            Self::LockedInsert => "IAEC_LOCKED_INSERT",
            // G2 Shared-Kernel MEP (4)
            Self::MepPipeFlange => "IMEP_PIPE_FLANGE",
            Self::HvacFlange => "IHVAC_FLANGE",
            Self::PlumbingPipeFlange => "IWT_PIPEFLANGE",
            Self::HvacValve => "IHVAC_VALVE",
            // G3 Non-Graphical Shells (7)
            Self::ObjectDict => "IAEC_OBJECT",
            Self::SettingDict => "IAEC_SETTING",
            Self::MaterialDict => "IAEC_MATERIAL",
            Self::FloorDef => "IAEC_FLOORDEF",
            Self::HvacAuxiliaryGraph => "IHVAC_AUXILIARYGRAPH",
            Self::MepPipeEquipmentBase => "IMEP_PIPE_EQUIPMENT_BASE",
            Self::MepPipeNodeBase => "IMEP_PIPE_NODE_BASE",
        }
    }

    /// Returns the functional group of this standard class.
    pub const fn group(self) -> StandardAecGroup {
        match self {
            Self::Arrow
            | Self::Wall
            | Self::Opening
            | Self::Column
            | Self::AxisLabel
            | Self::SymbElevation
            | Self::Text
            | Self::MText
            | Self::MultiLeader
            | Self::Dimension
            | Self::Sheet
            | Self::Space
            | Self::DrawingName => StandardAecGroup::CoreArch,
            Self::PlumbingFitting
            | Self::PlumbingPipe
            | Self::HvacDuct
            | Self::HvacDuctFitting
            | Self::HvacDuctFlange
            | Self::HvacPipeFitting
            | Self::HvacLabel => StandardAecGroup::CoreMep,
            Self::BlockInsert
            | Self::DrawingIndex
            | Self::RectStair
            | Self::CutLine
            | Self::IndexPointer
            | Self::LineStair
            | Self::SectionMark
            | Self::PromptSymbol
            | Self::NorthThumb => StandardAecGroup::ExtArchG1,
            Self::HvacDuctValve
            | Self::HvacTerminal
            | Self::HvacWaterEquipment
            | Self::PlumbingEquipment
            | Self::PlumbingValve
            | Self::HvacAxialFan => StandardAecGroup::ExtMepG1,
            Self::CircleWall
            | Self::PolyWall
            | Self::SectWall
            | Self::SectSlab
            | Self::SectBeam
            | Self::ArcStair
            | Self::CurveStair
            | Self::LockedInsert => StandardAecGroup::DerivedArchG2,
            Self::MepPipeFlange | Self::HvacFlange | Self::PlumbingPipeFlange | Self::HvacValve => {
                StandardAecGroup::DerivedMepG2
            }
            Self::ObjectDict
            | Self::SettingDict
            | Self::MaterialDict
            | Self::FloorDef
            | Self::HvacAuxiliaryGraph
            | Self::MepPipeEquipmentBase
            | Self::MepPipeNodeBase => StandardAecGroup::NonGraphicalShellG3,
        }
    }

    /// Returns `true` if this class is part of the Core 20 architectural/MEP parametric set.
    pub const fn is_core20(self) -> bool {
        matches!(
            self.group(),
            StandardAecGroup::CoreArch | StandardAecGroup::CoreMep
        )
    }

    /// Whether this class uses the polymorphic `EntityBase` header (`ver > 1` reads `imp_type_id` + `imp_ver`).
    pub const fn is_polymorphic(self) -> bool {
        matches!(
            self,
            Self::Space
                | Self::PlumbingFitting
                | Self::PlumbingPipe
                | Self::HvacDuct
                | Self::HvacDuctFitting
                | Self::HvacDuctFlange
                | Self::HvacPipeFitting
                | Self::HvacLabel
                | Self::HvacDuctValve
                | Self::HvacTerminal
                | Self::HvacWaterEquipment
                | Self::PlumbingEquipment
                | Self::PlumbingValve
                | Self::HvacAxialFan
                | Self::MepPipeFlange
                | Self::HvacFlange
                | Self::PlumbingPipeFlange
                | Self::HvacValve
                | Self::HvacAuxiliaryGraph
                | Self::MepPipeEquipmentBase
                | Self::MepPipeNodeBase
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

    #[test]
    fn standard_registry_maps_all_54_classes_with_bijective_wire_names() {
        let all = StandardAecClassKind::all_variants();
        assert_eq!(all.len(), 54);

        let mut seen_names = std::collections::HashSet::new();
        let mut core_arch = 0usize;
        let mut core_mep = 0usize;
        let mut ext_arch = 0usize;
        let mut ext_mep = 0usize;
        let mut drv_arch = 0usize;
        let mut drv_mep = 0usize;
        let mut shells = 0usize;

        for &kind in all {
            let wire = kind.canonical_std_dxf_name();
            assert!(
                seen_names.insert(wire),
                "duplicate canonical_std_dxf_name: {wire}"
            );
            assert_eq!(StandardAecClassKind::from_dxf_name(wire), Some(kind));
            assert_eq!(
                StandardAecClassKind::from_dxf_name(&format!("  {}  ", wire.to_ascii_lowercase())),
                Some(kind)
            );
            match kind.group() {
                StandardAecGroup::CoreArch => core_arch += 1,
                StandardAecGroup::CoreMep => core_mep += 1,
                StandardAecGroup::ExtArchG1 => ext_arch += 1,
                StandardAecGroup::ExtMepG1 => ext_mep += 1,
                StandardAecGroup::DerivedArchG2 => drv_arch += 1,
                StandardAecGroup::DerivedMepG2 => drv_mep += 1,
                StandardAecGroup::NonGraphicalShellG3 => shells += 1,
            }
        }

        assert_eq!(
            (core_arch, core_mep, ext_arch, ext_mep, drv_arch, drv_mep, shells),
            (13, 7, 9, 6, 8, 4, 7)
        );
        assert!(StandardAecClassKind::Space.is_polymorphic());
        assert!(StandardAecClassKind::HvacDuct.is_polymorphic());
        assert!(!StandardAecClassKind::Wall.is_polymorphic());
        assert_eq!(StandardAecClassKind::from_dxf_name("TCH_WALL"), None);
        assert_eq!(StandardAecClassKind::from_dxf_name("XCAD_UNKNOWN"), None);
    }
}
