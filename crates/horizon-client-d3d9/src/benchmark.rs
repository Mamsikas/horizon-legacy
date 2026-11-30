//! Balanced intervals for the dev SWVP standing suite.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trial {
    DenseIndices,
    SamplerReuse,
    GlintStaging,
    BaseTextureReuse,
    SolidClusters,
}

impl Trial {
    pub(super) fn enabled(self, software_vertices: bool) -> bool {
        software_vertices && matches!(self, Self::SolidClusters | Self::BaseTextureReuse)
    }
}

// Each arm appears once in every position, and every ordered pair of
// different arms occurs once within a block.
const ORDER: [[u8; 4]; 4] = [[0, 1, 3, 2], [1, 2, 0, 3], [2, 3, 1, 0], [3, 0, 2, 1]];
const ENDS: [u32; 4] = [38, 75, 113, 150];
const BLOCK_SECONDS: u32 = ENDS[3];
const WARMUP_SECONDS: u32 = 2;
const SOLID_GAP_VERTICES: u32 = 512;
pub const SECONDS: u32 = BLOCK_SECONDS * ORDER.len() as u32;

pub(super) fn solid_gap_min_vertices(software_vertices: bool, slot: Option<Slot>) -> Option<u32> {
    if !software_vertices {
        return None;
    }
    slot.map_or(Some(SOLID_GAP_VERTICES), Slot::solid_gap_min_vertices)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RouteArm {
    A,
    B,
    C,
}

impl RouteArm {
    pub const ARMS: [Self; 3] = [Self::A, Self::B, Self::C];

    pub fn command(self) -> &'static str {
        match self {
            Self::A => "route_a",
            Self::B => "route_b",
            Self::C => "route_c",
        }
    }

    pub fn slot(self) -> Slot {
        Slot {
            number: 0,
            arm: match self {
                Self::A => 0,
                Self::B => 1,
                Self::C => 2,
            },
            measuring: true,
            route: true,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Slot {
    pub number: u32,
    arm: u8,
    pub measuring: bool,
    route: bool,
}

impl Slot {
    pub fn at(elapsed_seconds: u32) -> Option<Self> {
        let block = elapsed_seconds / BLOCK_SECONDS;
        let order = ORDER.get(block as usize)?;
        let within = elapsed_seconds % BLOCK_SECONDS;
        let position = ENDS.partition_point(|&end| end <= within);
        let start = if position == 0 { 0 } else { ENDS[position - 1] };
        Some(Self {
            number: block * 4 + position as u32,
            arm: order[position],
            measuring: within - start >= WARMUP_SECONDS,
            route: false,
        })
    }

    pub(super) fn solid_gap_min_vertices(self) -> Option<u32> {
        (self.arm & 1 != 0 || self.solid_inner_gap().is_some()).then_some(SOLID_GAP_VERTICES)
    }

    pub(super) fn solid_inner_gap(self) -> Option<u32> {
        (self.route && self.arm == 2).then_some(SOLID_GAP_VERTICES)
    }

    pub(super) fn pack_visible_solid(self) -> bool {
        !self.route && self.arm & 2 != 0
    }

    pub(super) fn arm(self) -> char {
        char::from(b'A' + self.arm)
    }

    pub fn marker(self) -> String {
        format!(
            "DX9 benchmark slot={} trial={} arm={} measuring={} min_gap_vertices={} pack_visible={} inner_gap_vertices={}",
            self.number,
            if self.route {
                "SolidGapsRoute"
            } else {
                "SolidPack"
            },
            self.arm(),
            self.measuring,
            self.solid_gap_min_vertices().unwrap_or(0),
            self.pack_visible_solid(),
            self.solid_inner_gap().unwrap_or(0)
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn equal_measurement_time_and_balanced_order_for_the_four_arms() {
        assert_eq!(SECONDS, 600);
        let mut measured = [0; 4];
        for second in 0..SECONDS {
            let slot = Slot::at(second).unwrap();
            if slot.measuring {
                measured[usize::from(slot.arm)] += 1;
            }
        }
        assert_eq!(measured, [142; 4]);
        let mut transitions = [[0; 4]; 4];
        for order in ORDER {
            for pair in order.windows(2) {
                transitions[usize::from(pair[0])][usize::from(pair[1])] += 1;
            }
        }
        for (from, moves) in transitions.iter().enumerate() {
            for (to, &count) in moves.iter().enumerate() {
                assert_eq!(count, u8::from(from != to));
            }
        }
        assert!(Slot::at(SECONDS).is_none());
    }

    #[test]
    fn only_swvp_uses_the_measured_baseline_optimizations() {
        assert!(Trial::SolidClusters.enabled(true));
        assert!(Trial::BaseTextureReuse.enabled(true));
        for trial in [
            Trial::DenseIndices,
            Trial::SamplerReuse,
            Trial::GlintStaging,
        ] {
            assert!(!trial.enabled(true));
        }
        for trial in [Trial::SolidClusters, Trial::BaseTextureReuse] {
            assert!(!trial.enabled(false));
        }
    }

    #[test]
    fn arms_compare_the_two_changes_independently_and_together() {
        assert_eq!(
            [0, 1, 2, 3].map(|arm| {
                let slot = Slot {
                    number: 0,
                    arm,
                    measuring: true,
                    route: false,
                };
                (slot.solid_gap_min_vertices(), slot.pack_visible_solid())
            }),
            [
                (None, false),
                (Some(512), false),
                (None, true),
                (Some(512), true)
            ]
        );
    }

    #[test]
    fn dev_software_vertex_processing_defaults_to_b_and_route_a_overrides_it() {
        let [control, split, _] = RouteArm::ARMS.map(RouteArm::slot);
        assert_eq!(solid_gap_min_vertices(true, None), Some(512));
        assert_eq!(solid_gap_min_vertices(true, Some(control)), None);
        assert_eq!(solid_gap_min_vertices(true, Some(split)), Some(512));
        assert_eq!(solid_gap_min_vertices(false, None), None);
        assert_eq!(solid_gap_min_vertices(false, Some(split)), None);
        assert!(!control.pack_visible_solid());
        assert!(!split.pack_visible_solid());
        assert!(
            split
                .marker()
                .contains("trial=SolidGapsRoute arm=B measuring=true")
        );
    }

    #[test]
    fn route_c_adds_interior_culling_to_b_without_enabling_the_standing_pack() {
        let b = RouteArm::B.slot();
        let c = RouteArm::C.slot();
        assert_eq!(c.solid_gap_min_vertices(), b.solid_gap_min_vertices());
        assert_eq!(c.solid_inner_gap(), Some(512));
        assert_eq!(b.solid_inner_gap(), None);
        assert!(!c.pack_visible_solid());
        assert!(
            c.marker()
                .ends_with("pack_visible=false inner_gap_vertices=512")
        );
        for elapsed in 0..SECONDS {
            assert_eq!(Slot::at(elapsed).unwrap().solid_inner_gap(), None);
        }
    }
}
