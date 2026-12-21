//! All amounts are tokens, including the estimated serialized request overhead.
use super::ProviderPolicy;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AdaptiveBudget {
    pub input: usize,
    pub history: usize,
    pub tool_result: usize,
    pub sections: usize,
}

impl AdaptiveBudget {
    /// A reasoning retry must still fit the request that triggered it and
    /// its continuation guidance. Never reduce a working provider allowance.
    pub fn retry_output(window: usize, used: usize, current: u32, proposed: u32) -> u32 {
        let room = window.saturating_sub(used).saturating_sub(512);
        proposed
            .min(room.min(u32::MAX as usize) as u32)
            .max(current)
    }

    pub fn input_limit(window: usize, output: u32, estimated: bool) -> usize {
        // Estimated windows need extra slack for unknown tokenizers/templates.
        let percent = if estimated { 70 } else { 75 };
        let threshold = window / 100 * percent + window % 100 * percent / 100;
        threshold.min(window.saturating_sub(output as usize))
    }

    pub fn new(
        window: usize,
        output: u32,
        estimated: bool,
        policy: ProviderPolicy,
        base: usize,
        history_used: usize,
    ) -> Self {
        let input = Self::input_limit(window, output, estimated);
        let history = input.saturating_sub(base);
        let remaining = history.saturating_sub(history_used);
        Self {
            input,
            history,
            tool_result: policy.tool_result_limit(remaining),
            sections: (remaining / 12).min(super::CONTEXT_BUDGET_TOKENS),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retry_does_not_compact_away_the_active_task() {
        assert_eq!(
            AdaptiveBudget::retry_output(40_000, 30_000, 8192, 16384),
            9488
        );
        assert_eq!(
            AdaptiveBudget::retry_output(40_000, 39_999, 8192, 16384),
            8192
        );
        assert_eq!(
            AdaptiveBudget::retry_output(128_000, 24_000, 32768, 65536),
            65536
        );
    }

    #[test]
    fn retry_and_uncertain_windows_reserve_space() {
        for (output, estimated, expected) in [
            (4096, false, 96_000),
            (4096, true, 89_600),
            (32_768, true, 89_600),
            (65_536, false, 62_464),
            (130_000, false, 0),
        ] {
            let b = AdaptiveBudget::new(128_000, output, estimated, ProviderPolicy::Hosted, 0, 0);
            assert_eq!(b.input, expected);
        }
    }

    #[test]
    fn pressure_shrinks_optional_payloads_without_underflow() {
        let plan =
            |used| AdaptiveBudget::new(32_000, 4096, false, ProviderPolicy::Local, 4000, used);
        assert_eq!(plan(0).history, 20_000);
        assert_eq!(plan(0).tool_result, 2048);
        assert_eq!(plan(19_040).tool_result, 120);
        assert_eq!(plan(19_040).sections, 80);
        assert_eq!(plan(usize::MAX).tool_result, 0);
        assert_eq!(plan(usize::MAX).sections, 0);
    }

    #[test]
    fn route_controls_limits_even_for_identical_model_names() {
        let route = |id, local| ProviderPolicy::resolve(Some(id), "auto", local);
        assert_eq!(
            route("fireworks", false).fallback_output(128_000, 4096),
            32_768
        );
        assert_eq!(route("custom", false).fallback_output(128_000, 4096), 4096);
        assert_eq!(route("custom", true).fallback_output(8192, 4096), 1024);
        assert_eq!(route("custom", false).tool_result_limit(6000), 1000);
        assert_eq!(route("openai", false).tool_result_limit(6000), 1500);
    }
}
