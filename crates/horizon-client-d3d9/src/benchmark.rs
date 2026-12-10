//! Balanced intervals for the dev SWVP standing suite.

use crate::SOLID_GAP_VERTICES;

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
// B and the finer bounds each occupy every position twice, alternating
// the order of adjacent pairs to balance scene drift.
const FINE_ORDER: [[u8; 4]; 4] = [[1, 2, 2, 1], [2, 1, 1, 2], [1, 2, 2, 1], [2, 1, 1, 2]];
const ENDS: [u32; 4] = [38, 75, 113, 150];
const BLOCK_SECONDS: u32 = ENDS[3];
const WARMUP_SECONDS: u32 = 2;
pub const SECONDS: u32 = BLOCK_SECONDS * ORDER.len() as u32;

pub(super) fn solid_gap_min_vertices(software_vertices: bool, slot: Option<Slot>) -> Option<u32> {
    if !software_vertices {
        return None;
    }
    slot.map_or(Some(SOLID_GAP_VERTICES), Slot::solid_gap_min_vertices)
}

/// Add each real implementation here to include it in the same capture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntityArm {
    FaceBlocks,
    BatchStorage,
    FaceBlocksControl,
}

impl EntityArm {
    const ARMS: &[Self] = &[Self::FaceBlocks, Self::BatchStorage];

    const CONTROL: &[Self] = &[Self::FaceBlocks, Self::FaceBlocksControl];

    pub fn name(self) -> &'static str {
        match self {
            Self::BatchStorage => "batch_storage",
            Self::FaceBlocksControl => "face_blocks_control",
            Self::FaceBlocks => "face_blocks",
        }
    }
}

// Each round visits every implementation. Reverse alternate rounds to balance
// early/late exposure; rotate pairs of rounds for suites with more than two arms.
// For larger suites extend the run to keep enough complete 5 s span blocks.
const ENTITY_ROUNDS: u32 = 18;
const ENTITY_MEASURED_SECONDS: u32 = 720;
const ENTITY_WARMUP: u32 = 5;
const fn entity_slot_seconds(arms: u32) -> u32 {
    let blocks = ENTITY_MEASURED_SECONDS.div_ceil(ENTITY_ROUNDS * arms * 5);
    let measured = if blocks < 2 { 10 } else { blocks * 5 };
    measured + ENTITY_WARMUP
}

const fn entity_duration(arms: u32) -> u32 {
    ENTITY_ROUNDS * arms * entity_slot_seconds(arms)
}

pub const ENTITY_SECONDS: u32 = entity_duration(EntityArm::ARMS.len() as u32);
pub const ENTITY_CONTROL_SECONDS: u32 = entity_duration(EntityArm::CONTROL.len() as u32);

fn entity_interval(second: u32, arms: u32) -> Option<(u32, u32, bool)> {
    let width = entity_slot_seconds(arms);
    let slot = second / width;
    let round = slot / arms;
    if round >= ENTITY_ROUNDS {
        return None;
    }
    let position = slot % arms;
    let position = if round % 2 == 0 {
        position
    } else {
        arms - 1 - position
    };
    let rotation = if arms > 2 { round / 2 } else { 0 };
    Some((
        slot,
        (position + rotation) % arms,
        second % width >= ENTITY_WARMUP,
    ))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RouteArm {
    A,
    B,
    FineClusters,
}

impl RouteArm {
    pub const ARMS: [Self; 3] = [Self::A, Self::B, Self::FineClusters];

    pub fn command(self) -> &'static str {
        match self {
            Self::A => "route_a",
            Self::B => "route_b",
            Self::FineClusters => "route_fine",
        }
    }

    pub fn slot(self) -> Slot {
        Slot {
            number: 0,
            arm: match self {
                Self::A => 0,
                Self::B => 1,
                Self::FineClusters => 2,
            },
            measuring: true,
            trial: TrialKind::Route,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Slot {
    pub number: u32,
    arm: u32,
    pub measuring: bool,
    trial: TrialKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TrialKind {
    Entity(EntityArm),
    SolidPack,
    FineStanding,
    Route,
}

impl Slot {
    pub fn at(elapsed_seconds: u32) -> Option<Self> {
        Self::scheduled(elapsed_seconds, &ORDER, TrialKind::SolidPack)
    }

    pub fn entity_at(second: u32, reverse: bool, control: bool) -> Option<Self> {
        let variants = if control {
            EntityArm::CONTROL
        } else {
            EntityArm::ARMS
        };
        let arms = variants.len() as u32;
        let (number, index, measuring) = entity_interval(second, arms)?;
        let index = if reverse { arms - 1 - index } else { index };
        let variant = variants[index as usize];
        Some(Self {
            number,
            arm: index,
            measuring,
            trial: TrialKind::Entity(variant),
        })
    }

    pub fn entity_arm(self) -> Option<EntityArm> {
        if let TrialKind::Entity(arm) = self.trial {
            Some(arm)
        } else {
            None
        }
    }

    pub fn fine_at(elapsed_seconds: u32) -> Option<Self> {
        Self::scheduled(elapsed_seconds, &FINE_ORDER, TrialKind::FineStanding)
    }

    fn scheduled(elapsed_seconds: u32, schedule: &[[u8; 4]; 4], trial: TrialKind) -> Option<Self> {
        let block = elapsed_seconds / BLOCK_SECONDS;
        let order = schedule.get(block as usize)?;
        let within = elapsed_seconds % BLOCK_SECONDS;
        let position = ENDS.partition_point(|&end| end <= within);
        let start = if position == 0 { 0 } else { ENDS[position - 1] };
        Some(Self {
            number: block * 4 + position as u32,
            arm: u32::from(order[position]),
            measuring: within - start >= WARMUP_SECONDS,
            trial,
        })
    }

    pub(super) fn solid_gap_min_vertices(self) -> Option<u32> {
        (self.arm & 1 != 0 || self.fine_clusters()).then_some(SOLID_GAP_VERTICES)
    }

    pub(super) fn fine_clusters(self) -> bool {
        matches!(self.trial, TrialKind::Entity(_))
            || (self.trial != TrialKind::SolidPack && self.arm == 2)
    }

    pub(super) fn pack_visible_solid(self) -> bool {
        self.trial == TrialKind::SolidPack && self.arm & 2 != 0
    }

    pub(super) fn arm(self) -> String {
        if self.arm < 26 {
            char::from(b'A' + self.arm as u8).to_string()
        } else {
            (self.arm + 1).to_string()
        }
    }

    pub fn marker(self) -> String {
        if let TrialKind::Entity(variant) = self.trial {
            return format!(
                "DX9 benchmark slot={} trial=Entity arm={} variant={} measuring={}",
                self.number,
                self.arm(),
                variant.name(),
                self.measuring
            );
        }
        format!(
            "DX9 benchmark slot={} trial={} arm={} measuring={} min_gap_vertices={} pack_visible={}",
            self.number,
            match self.trial {
                TrialKind::Entity(_) => unreachable!(),
                TrialKind::SolidPack => "SolidPack",
                TrialKind::FineStanding => "SolidFineClusters",
                TrialKind::Route if self.fine_clusters() => "SolidFineClustersRoute",
                TrialKind::Route => "SolidGapsRoute",
            },
            self.arm(),
            self.measuring,
            self.solid_gap_min_vertices().unwrap_or(0),
            self.pack_visible_solid()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entity_suite_balances_exposure_and_keeps_distribution_terrain() {
        for arms in [1, 2, 3, 4, 7, 30] {
            let width = entity_slot_seconds(arms);
            let duration = ENTITY_ROUNDS * arms * width;
            assert!(duration - ENTITY_ROUNDS * arms * ENTITY_WARMUP >= 600);
            let mut totals = vec![0; arms as usize];
            for round in 0..ENTITY_ROUNDS {
                let mut visited = vec![false; arms as usize];
                for second in round * arms * width..(round + 1) * arms * width {
                    let (_, arm, measuring) = entity_interval(second, arms).unwrap();
                    visited[arm as usize] = true;
                    totals[arm as usize] += u32::from(measuring);
                }
                assert!(visited.iter().all(|v| *v));
            }
            assert!(
                totals
                    .iter()
                    .all(|&total| total == ENTITY_ROUNDS * (width - 5))
            );
            assert_eq!(entity_interval(duration, arms), None);
        }
        for second in 0..ENTITY_SECONDS {
            let slot = Slot::entity_at(second, false, false).unwrap();
            assert!(slot.fine_clusters());
            assert_eq!(slot.solid_gap_min_vertices(), Some(SOLID_GAP_VERTICES));
            assert!(!slot.pack_visible_solid());
        }
        assert_eq!(ENTITY_SECONDS, 900);
        for reverse in [false, true] {
            let mut totals = [0; 2];
            let mut first = [0; 2];
            for second in 0..ENTITY_SECONDS {
                let active = Slot::entity_at(second, reverse, false).unwrap();
                let control = Slot::entity_at(second, reverse, true).unwrap();
                assert_eq!(
                    (active.arm, active.measuring),
                    (control.arm, control.measuring)
                );
                assert_eq!(
                    control.entity_arm(),
                    Some(if active.arm == 0 {
                        EntityArm::FaceBlocks
                    } else {
                        EntityArm::FaceBlocksControl
                    })
                );
                totals[active.arm as usize] += u32::from(active.measuring);
                if second % 50 == 0 {
                    first[active.arm as usize] += 1;
                }
            }
            assert_eq!(totals, [360; 2]);
            assert_eq!(first, [9; 2]);
        }
    }

    #[test]
    fn equal_measurement_time_and_balanced_order_for_the_four_arms() {
        assert_eq!(SECONDS, 600);
        let mut measured = [0; 4];
        for second in 0..SECONDS {
            let slot = Slot::at(second).unwrap();
            if slot.measuring {
                measured[slot.arm as usize] += 1;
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
    fn fine_standing_compares_against_b_with_equal_exposure() {
        let mut seconds = [0; 4];
        let mut order = Vec::new();
        for second in 0..SECONDS {
            let slot = Slot::fine_at(second).unwrap();
            assert_eq!(slot.solid_gap_min_vertices(), Some(512));
            assert!(!slot.pack_visible_solid());
            assert_eq!(slot.fine_clusters(), slot.arm() == "C");
            if !slot.measuring && order.len() == slot.number as usize {
                order.push(slot.arm());
            }
            if slot.measuring {
                seconds[slot.arm as usize] += 1;
            }
        }
        assert_eq!(order.concat(), "BCCBCBBCBCCBCBBC");
        assert_eq!(seconds, [0, 284, 284, 0]);
        assert!(Slot::fine_at(SECONDS).is_none());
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
                    trial: TrialKind::SolidPack,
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
        let [control, split, fine] = RouteArm::ARMS.map(RouteArm::slot);
        assert_eq!(solid_gap_min_vertices(true, None), Some(512));
        assert_eq!(solid_gap_min_vertices(true, Some(control)), None);
        assert_eq!(solid_gap_min_vertices(true, Some(split)), Some(512));
        assert_eq!(solid_gap_min_vertices(false, None), None);
        assert_eq!(solid_gap_min_vertices(false, Some(split)), None);
        assert!(!control.pack_visible_solid());
        assert!(!split.pack_visible_solid());
        assert_eq!(solid_gap_min_vertices(true, Some(fine)), Some(512));
        assert!(!split.fine_clusters());
        assert!(!fine.pack_visible_solid());
        assert!(fine.fine_clusters());
        assert!(fine.marker().contains("trial=SolidFineClustersRoute arm=C"));
        assert!(
            split
                .marker()
                .contains("trial=SolidGapsRoute arm=B measuring=true")
        );
    }
}
