//! The budget (ARCHITECTURE section 7, "Budget").
//!
//! WP-4.3 fills this module: pricing from the data pack, the ledger table
//! (its own migration), the monthly cap, per-plugin sub-caps, the research
//! sub-cap and daily limit, the 80% admin notice and the cache. WP-4.1 ships
//! the stub below: [`Budget::check`] allows every call and
//! [`Budget::record`] records nothing. The ladder calls `check` before every
//! hosted call and `record` after every one that returned.

use fa_core::PluginId;

use crate::provider::Usage;

/// A rung of the ladder that costs money.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Step {
    /// Step 3: Jev.
    Jev,
    /// Step 4: a cloud LLM.
    Cloud,
}

/// What the call is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CallKind {
    /// `decide.classify`.
    Classify,
    /// `decide.generate`.
    Generate,
    /// `decide.research`.
    Research,
}

/// Why a hosted call may not be made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    /// A short reason for logs (never shown to plugins).
    pub reason: &'static str,
}

/// The ledger and the caps. Cheap to clone.
#[derive(Debug, Clone, Default)]
pub struct Budget;

impl Budget {
    /// A budget with the stub rules.
    #[must_use]
    pub fn new() -> Self {
        Self
    }

    /// Whether `plugin` may make a `kind` call at `step` now.
    #[allow(clippy::unused_async)]
    pub async fn check(
        &self,
        _step: Step,
        _plugin: &PluginId,
        _kind: CallKind,
    ) -> Result<(), Refusal> {
        Ok(())
    }

    /// A call at `step` to `model` returned; writes it to the ledger.
    #[allow(clippy::unused_async)]
    pub async fn record(&self, _step: Step, _plugin: &PluginId, _model: &str, _usage: &Usage) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn the_stub_allows_everything() {
        let b = Budget::new();
        let p = PluginId::parse("gifts").unwrap();
        assert!(b.check(Step::Cloud, &p, CallKind::Generate).await.is_ok());
        b.record(Step::Cloud, &p, "m", &Usage::default()).await;
    }
}
