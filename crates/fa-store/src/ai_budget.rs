//! The AI budget's tables (WP-4.3): the ledger of hosted calls, the caps, the
//! monthly notices and the cache of identical requests. `fa-gateway` owns
//! the rules; this module only stores and sums.
//!
//! Money is whole micro-dollars. The ledger holds no prompt or answer text.
//! A cache value is sealed (bound to its key) even though the gateway only
//! caches redacted or public text.

use fa_core::Timestamp;
use sqlx::{Row, SqlitePool};

use crate::crypto::FieldCipher;
use crate::{StoreError, time};

/// One hosted call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LedgerEntry {
    /// When it returned.
    pub at: Timestamp,
    /// `YYYY-MM` in the family's time zone.
    pub month: String,
    /// `YYYY-MM-DD` in the family's time zone.
    pub day: String,
    /// The calling plugin.
    pub plugin: String,
    /// `jev` or `cloud`.
    pub step: String,
    /// `classify`, `generate` or `research`.
    pub kind: String,
    /// The provider named by the pricing pack.
    pub provider: String,
    /// The model.
    pub model: String,
    /// Tokens sent.
    pub input_tokens: u64,
    /// Tokens received.
    pub output_tokens: u64,
    /// Web searches billed.
    pub searches: u32,
    /// Cost, micro-dollars.
    pub cost_micro: u64,
}

/// Month totals.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Sums {
    /// All calls.
    pub total_micro: u64,
    /// Research calls.
    pub research_micro: u64,
}

/// One plugin's month.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginSpend {
    /// The plugin.
    pub plugin: String,
    /// Calls.
    pub calls: u64,
    /// Cost, micro-dollars.
    pub cost_micro: u64,
    /// Of which research.
    pub research_micro: u64,
}

/// The admin's caps; `None` means the default from the server settings.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BudgetSettings {
    /// Family monthly cap, micro-dollars.
    pub family_cap_micro: Option<u64>,
    /// Research sub-cap, micro-dollars.
    pub research_cap_micro: Option<u64>,
    /// Research requests a plugin may make per day.
    pub research_daily_limit: Option<u32>,
    /// Per-plugin monthly caps, micro-dollars.
    pub plugin_caps: Vec<(String, u64)>,
}

/// The budget's tables.
pub struct AiBudget<'a> {
    pool: &'a SqlitePool,
    cipher: &'a FieldCipher,
}

fn int(v: u64) -> i64 {
    i64::try_from(v).unwrap_or(i64::MAX)
}

fn uint(v: i64) -> u64 {
    u64::try_from(v).unwrap_or(0)
}

pub(crate) fn aad(key: &str) -> Vec<u8> {
    format!("ai_cache:{key}").into_bytes()
}

impl<'a> AiBudget<'a> {
    pub(crate) fn new(pool: &'a SqlitePool, cipher: &'a FieldCipher) -> Self {
        Self { pool, cipher }
    }

    /// Writes one call to the ledger.
    pub async fn add(&self, e: &LedgerEntry) -> Result<(), StoreError> {
        sqlx::query(
            "INSERT INTO ai_ledger (at, month, day, plugin, step, kind, provider, model, \
             input_tokens, output_tokens, searches, cost_micro) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(time::to_db(&e.at))
        .bind(&e.month)
        .bind(&e.day)
        .bind(&e.plugin)
        .bind(&e.step)
        .bind(&e.kind)
        .bind(&e.provider)
        .bind(&e.model)
        .bind(int(e.input_tokens))
        .bind(int(e.output_tokens))
        .bind(i64::from(e.searches))
        .bind(int(e.cost_micro))
        .execute(self.pool)
        .await?;
        Ok(())
    }

    /// Totals for a month.
    pub async fn sums(&self, month: &str) -> Result<Sums, StoreError> {
        let row = sqlx::query(
            "SELECT COALESCE(SUM(cost_micro), 0) AS total, \
             COALESCE(SUM(CASE WHEN kind = 'research' THEN cost_micro ELSE 0 END), 0) AS research \
             FROM ai_ledger WHERE month = ?",
        )
        .bind(month)
        .fetch_one(self.pool)
        .await?;
        Ok(Sums {
            total_micro: uint(row.get("total")),
            research_micro: uint(row.get("research")),
        })
    }

    /// What one plugin spent in a month.
    pub async fn plugin_month(&self, month: &str, plugin: &str) -> Result<u64, StoreError> {
        let row = sqlx::query(
            "SELECT COALESCE(SUM(cost_micro), 0) AS total FROM ai_ledger \
             WHERE month = ? AND plugin = ?",
        )
        .bind(month)
        .bind(plugin)
        .fetch_one(self.pool)
        .await?;
        Ok(uint(row.get("total")))
    }

    /// Research calls one plugin made on a day.
    pub async fn research_calls_on(&self, day: &str, plugin: &str) -> Result<u64, StoreError> {
        let row = sqlx::query(
            "SELECT COUNT(*) AS n FROM ai_ledger \
             WHERE day = ? AND plugin = ? AND kind = 'research'",
        )
        .bind(day)
        .bind(plugin)
        .fetch_one(self.pool)
        .await?;
        Ok(uint(row.get("n")))
    }

    /// Each plugin's month, biggest spender first.
    pub async fn by_plugin(&self, month: &str) -> Result<Vec<PluginSpend>, StoreError> {
        let rows = sqlx::query(
            "SELECT plugin, COUNT(*) AS calls, SUM(cost_micro) AS total, \
             SUM(CASE WHEN kind = 'research' THEN cost_micro ELSE 0 END) AS research \
             FROM ai_ledger WHERE month = ? GROUP BY plugin ORDER BY total DESC, plugin",
        )
        .bind(month)
        .fetch_all(self.pool)
        .await?;
        Ok(rows
            .iter()
            .map(|r| PluginSpend {
                plugin: r.get("plugin"),
                calls: uint(r.get("calls")),
                cost_micro: uint(r.get("total")),
                research_micro: uint(r.get("research")),
            })
            .collect())
    }

    /// The admin's caps.
    pub async fn settings(&self) -> Result<BudgetSettings, StoreError> {
        let row = sqlx::query(
            "SELECT family_cap_micro, research_cap_micro, research_daily_limit \
             FROM ai_budget_settings WHERE id = 1",
        )
        .fetch_optional(self.pool)
        .await?;
        let caps = sqlx::query("SELECT plugin, cap_micro FROM ai_plugin_caps ORDER BY plugin")
            .fetch_all(self.pool)
            .await?;
        let mut s = BudgetSettings {
            plugin_caps: caps
                .iter()
                .map(|r| (r.get::<String, _>("plugin"), uint(r.get("cap_micro"))))
                .collect(),
            ..BudgetSettings::default()
        };
        if let Some(r) = row {
            let opt = |c: &str| -> Option<i64> { r.get(c) };
            s.family_cap_micro = opt("family_cap_micro").map(uint);
            s.research_cap_micro = opt("research_cap_micro").map(uint);
            s.research_daily_limit =
                opt("research_daily_limit").map(|v| u32::try_from(v).unwrap_or(u32::MAX));
        }
        Ok(s)
    }

    /// Replaces the caps (all of them, in one transaction).
    pub async fn set_settings(&self, s: &BudgetSettings) -> Result<(), StoreError> {
        let mut tx = crate::begin_write(self.pool).await?;
        sqlx::query(
            "INSERT INTO ai_budget_settings (id, family_cap_micro, research_cap_micro, \
             research_daily_limit) VALUES (1, ?, ?, ?) \
             ON CONFLICT(id) DO UPDATE SET family_cap_micro = excluded.family_cap_micro, \
             research_cap_micro = excluded.research_cap_micro, \
             research_daily_limit = excluded.research_daily_limit",
        )
        .bind(s.family_cap_micro.map(int))
        .bind(s.research_cap_micro.map(int))
        .bind(s.research_daily_limit.map(i64::from))
        .execute(&mut *tx)
        .await?;
        sqlx::query("DELETE FROM ai_plugin_caps")
            .execute(&mut *tx)
            .await?;
        for (plugin, cap) in &s.plugin_caps {
            sqlx::query("INSERT INTO ai_plugin_caps (plugin, cap_micro) VALUES (?, ?)")
                .bind(plugin)
                .bind(int(*cap))
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// Records that the `kind` notice (`warning` or `stopped`) for `month` is
    /// being sent. True the first time only.
    pub async fn claim_notice(
        &self,
        month: &str,
        kind: &str,
        now: Timestamp,
    ) -> Result<bool, StoreError> {
        let done = sqlx::query(
            "INSERT OR IGNORE INTO ai_budget_notices (month, kind, at) VALUES (?, ?, ?)",
        )
        .bind(month)
        .bind(kind)
        .bind(time::to_db(&now))
        .execute(self.pool)
        .await?;
        Ok(done.rows_affected() == 1)
    }

    /// A cached answer that has not expired.
    pub async fn cache_get(&self, key: &str, now: Timestamp) -> Result<Option<String>, StoreError> {
        let row = sqlx::query("SELECT value FROM ai_cache WHERE key = ? AND expires_at > ?")
            .bind(key)
            .bind(time::to_db(&now))
            .fetch_optional(self.pool)
            .await?;
        let Some(row) = row else { return Ok(None) };
        let sealed: Vec<u8> = row.get("value");
        let plain = self.cipher.open(&sealed, &aad(key))?;
        String::from_utf8(plain.to_vec())
            .map(Some)
            .map_err(|_| StoreError::Corrupt("ai_cache.value"))
    }

    /// Stores an answer until `expires_at`, then drops expired rows and, if
    /// more than `max_entries` remain, the oldest.
    pub async fn cache_put(
        &self,
        key: &str,
        kind: &str,
        value: &str,
        now: Timestamp,
        expires_at: Timestamp,
        max_entries: u32,
    ) -> Result<(), StoreError> {
        let sealed = self.cipher.seal(value.as_bytes(), &aad(key))?;
        sqlx::query(
            "INSERT INTO ai_cache (key, kind, value, created_at, expires_at) \
             VALUES (?, ?, ?, ?, ?) ON CONFLICT(key) DO UPDATE SET kind = excluded.kind, \
             value = excluded.value, created_at = excluded.created_at, \
             expires_at = excluded.expires_at",
        )
        .bind(key)
        .bind(kind)
        .bind(sealed)
        .bind(time::to_db(&now))
        .bind(time::to_db(&expires_at))
        .execute(self.pool)
        .await?;
        sqlx::query("DELETE FROM ai_cache WHERE expires_at <= ?")
            .bind(time::to_db(&now))
            .execute(self.pool)
            .await?;
        sqlx::query(
            "DELETE FROM ai_cache WHERE key IN (SELECT key FROM ai_cache \
             ORDER BY created_at DESC, key LIMIT -1 OFFSET ?)",
        )
        .bind(i64::from(max_entries))
        .execute(self.pool)
        .await?;
        Ok(())
    }

    /// How many answers are cached (expired ones included until the next put).
    pub async fn cache_len(&self) -> Result<u64, StoreError> {
        let row = sqlx::query("SELECT COUNT(*) AS n FROM ai_cache")
            .fetch_one(self.pool)
            .await?;
        Ok(uint(row.get("n")))
    }
}
