//! Temporary solid-pass experiment. Resolve the program after batch planning
//! so even the diagnostic paths retain the original sort keys and index ranges.
use crate::FogProgram;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Policy {
    Reference,
    Dual,
    Shader,
    DualShader,
    Off,
    KeepPosition,
}

impl Policy {
    pub fn from_id(path: u8) -> Option<Self> {
        Some(match path {
            0 => Self::Reference,
            1 => Self::Dual,
            2 => Self::Shader,
            3 => Self::DualShader,
            4 => Self::Off,
            5 => Self::KeepPosition,
            _ => return None,
        })
    }

    pub fn vertex_shader(self) -> bool {
        matches!(self, Self::Shader | Self::DualShader)
    }

    pub fn program(self, original: FogProgram) -> FogProgram {
        match self {
            // The second ramp is already known to be zero on these sections.
            Self::Dual | Self::DualShader if original.position() => FogProgram::Dual,
            Self::Off | Self::KeepPosition => FogProgram::Unfogged,
            _ => original,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_two_diagnostic_windows_disable_fog() {
        use FogProgram::*;
        assert!(Policy::from_id(u8::MAX).is_none());
        for path in 0..=5 {
            let policy = Policy::from_id(path).unwrap();
            assert_eq!(policy.vertex_shader(), matches!(path, 2 | 3));
            for original in [Dual, Environment, Distance, Unfogged, FullyFogged] {
                let expected = match (path, original) {
                    (4 | 5, _) => Unfogged,
                    (1 | 3, Environment | Distance) => Dual,
                    _ => original,
                };
                assert_eq!(policy.program(original), expected);
            }
        }
    }
}
