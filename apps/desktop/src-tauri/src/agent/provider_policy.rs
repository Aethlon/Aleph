//! Request policy for the selected route. Never infer a route from a model name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProviderPolicy {
    Local,
    NexusAuto,
    Custom,
    Hosted,
}

impl ProviderPolicy {
    pub fn resolve(provider: Option<&str>, model: &str, local: bool) -> Self {
        match provider {
            _ if local => Self::Local,
            Some("fireworks") if model.eq_ignore_ascii_case("auto") => Self::NexusAuto,
            Some("custom") | None => Self::Custom,
            _ => Self::Hosted,
        }
    }

    /// Only used when neither discovery nor the bundled catalog has a limit.
    pub fn fallback_output(self, window: u32, default: u32) -> u32 {
        let (target, divisor) = match self {
            Self::NexusAuto => (32_768, 2),
            Self::Local => (default, 8),
            Self::Custom | Self::Hosted => (default, 4),
        };
        target.min(window / divisor).max(1)
    }

    /// Keep most of the remaining history space available for later turns.
    pub fn tool_result_limit(self, remaining: usize) -> usize {
        let (cap, divisor) = match self {
            Self::Local => (2_048, 8),
            Self::Custom => (4_096, 6),
            Self::Hosted | Self::NexusAuto => (8_192, 4),
        };
        cap.min(remaining / divisor)
    }
}
