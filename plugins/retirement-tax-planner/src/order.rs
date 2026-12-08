//! Withdrawal order: which accounts to draw on first.
//!
//! A general rule of thumb, stated with its caveats, not a recommendation
//! for one household. It is plain code because the rule has no figures in
//! it (nothing for a data pack) and the scenario host cannot evaluate
//! decision tables (DECISIONS 621). The projection uses [`rank`] to decide
//! which account a withdrawal comes from.

use fa_plugin_sdk::summary_files::financial::AccountType;

/// A group of accounts drawn on together.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    /// Cash and investment accounts that are taxed as you go.
    Taxable,
    /// Traditional 401(k) and IRA: taxed when money comes out.
    TaxDeferred,
    /// Roth 401(k) and IRA.
    Roth,
    /// Health savings account.
    Health,
}

impl Group {
    /// The group an account belongs to, or `None` for accounts that are not
    /// drawn on in the projection (529 plans, pensions, annuities, other).
    #[must_use]
    pub fn of(kind: AccountType) -> Option<Self> {
        match kind {
            AccountType::Cash | AccountType::Taxable => Some(Self::Taxable),
            AccountType::Trad401k | AccountType::TradIra => Some(Self::TaxDeferred),
            AccountType::Roth401k | AccountType::RothIra => Some(Self::Roth),
            AccountType::Hsa => Some(Self::Health),
            AccountType::Edu529
            | AccountType::Pension
            | AccountType::Annuity
            | AccountType::Other => None,
        }
    }

    /// A short name for screens.
    #[must_use]
    pub fn title(self) -> &'static str {
        match self {
            Self::Taxable => "Cash and taxable investment accounts",
            Self::TaxDeferred => "Traditional 401(k) and IRA accounts",
            Self::Roth => "Roth 401(k) and Roth IRA accounts",
            Self::Health => "Health savings account",
        }
    }

    /// Why this group sits where it does, in general terms.
    #[must_use]
    pub fn why(self) -> &'static str {
        match self {
            Self::Taxable => {
                "Money here has already been taxed, so drawing on it first adds the least to your taxable income, and it lets the accounts below keep growing."
            }
            Self::TaxDeferred => {
                "Every dollar taken out is taxed as ordinary income. These accounts also carry minimum withdrawals from a certain age, so they cannot be left alone for ever."
            }
            Self::Roth => {
                "Withdrawals that follow the rules are generally not taxed, so these are kept for last, where they have the longest to grow and can help in a year when you need a lot."
            }
            Self::Health => {
                "Money used for medical costs generally comes out untaxed, so it is best kept for that rather than for everyday spending."
            }
        }
    }
}

/// The order a withdrawal draws on accounts: lower first. `None` for
/// accounts that are not drawn on.
#[must_use]
pub fn rank(kind: AccountType) -> Option<u8> {
    match kind {
        AccountType::Cash => Some(0),
        AccountType::Taxable => Some(1),
        AccountType::Trad401k | AccountType::TradIra => Some(2),
        AccountType::Roth401k | AccountType::RothIra => Some(3),
        AccountType::Hsa => Some(4),
        _ => None,
    }
}

/// One step of the order for a household.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    pub group: Group,
    /// The household's account types in this group, in the file.
    pub accounts: Vec<AccountType>,
}

/// The household's order: only the groups it has, first to last.
#[must_use]
pub fn order(kinds: &[AccountType]) -> Vec<Step> {
    [
        Group::Taxable,
        Group::TaxDeferred,
        Group::Roth,
        Group::Health,
    ]
    .into_iter()
    .filter_map(|group| {
        let mut accounts: Vec<AccountType> = Vec::new();
        for k in kinds {
            if Group::of(*k) == Some(group) && !accounts.contains(k) {
                accounts.push(*k);
            }
        }
        (!accounts.is_empty()).then_some(Step { group, accounts })
    })
    .collect()
}

/// Caveats that apply to everyone, in plain words and without figures.
pub const CAVEATS: [&str; 5] = [
    "This is a rule of thumb. The best order depends on your tax bracket each year, and a tax professional can test it against your situation.",
    "Taking money from a traditional account raises that year's taxable income. In a low-income year it can pay to take some from those accounts earlier, on purpose.",
    "Minimum withdrawals from traditional accounts start at an age set by law. Check the current rules for your birth year.",
    "Taking money out before the age limits for these accounts can bring a penalty on top of tax.",
    "Higher taxable income can change how much of Social Security is taxed and the cost of some health premiums.",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worked_example_order_for_a_household_with_four_kinds_of_account() {
        // Accounts in the file, in any order: Roth IRA, cash, traditional
        // 401(k), a 529 plan, a traditional IRA.
        //   step 1 taxable:     cash
        //   step 2 tax-deferred: traditional 401(k), traditional IRA (file order)
        //   step 3 Roth:        Roth IRA
        //   the 529 plan is not drawn on
        let kinds = [
            AccountType::RothIra,
            AccountType::Cash,
            AccountType::Trad401k,
            AccountType::Edu529,
            AccountType::TradIra,
        ];
        let steps = order(&kinds);
        assert_eq!(
            steps,
            vec![
                Step {
                    group: Group::Taxable,
                    accounts: vec![AccountType::Cash]
                },
                Step {
                    group: Group::TaxDeferred,
                    accounts: vec![AccountType::Trad401k, AccountType::TradIra]
                },
                Step {
                    group: Group::Roth,
                    accounts: vec![AccountType::RothIra]
                },
            ]
        );
    }

    #[test]
    fn ranks_agree_with_groups() {
        assert!(rank(AccountType::Cash) < rank(AccountType::Taxable));
        assert!(rank(AccountType::Taxable) < rank(AccountType::Trad401k));
        assert_eq!(rank(AccountType::Trad401k), rank(AccountType::TradIra));
        assert!(rank(AccountType::TradIra) < rank(AccountType::Roth401k));
        assert!(rank(AccountType::RothIra) < rank(AccountType::Hsa));
        assert_eq!(rank(AccountType::Pension), None);
        for k in AccountType::ALL {
            assert_eq!(rank(*k).is_some(), Group::of(*k).is_some());
        }
    }

    #[test]
    fn no_drawable_accounts_gives_no_steps() {
        assert!(order(&[AccountType::Annuity]).is_empty());
        assert!(order(&[]).is_empty());
    }
}
