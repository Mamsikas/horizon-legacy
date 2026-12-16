//! One choice for both preparation and submission. The renderer must
//! never interpret an ordered, deferred item marker as ordinary geometry.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum EntityTrial {
    Reference,
    // The reference geometry stream, passed to the current DX9 converter.
    ConvertOnly,
    // Previous production candidate (f002782c3c), including its empty passes.
    Previous,
    #[default]
    Full,
    LiveItems,
    NoReplay,
    NoFlat,
    NoCartSharing,
    NoShelfWalls,
    NoDecorWalls,
    NoMobWalls,
    NoMotion,
    StagedDynamic,
    FullStatic,
    ResidentItems,
    EagerItems,
    NoItemFilter,
    NoItemJoin,
    NoItemLayout,
    NoResident,
    NoBatchReuse,
    NoUvPlans,
    NoCompactFoil,
}

impl EntityTrial {
    pub fn live_items(self) -> bool {
        matches!(self, Self::Reference | Self::ConvertOnly | Self::LiveItems)
    }
}
