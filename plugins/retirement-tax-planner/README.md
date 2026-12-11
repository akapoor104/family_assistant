# Retirement and tax planner

Reads the household's financial summary file (interview, manual edit or
import; `fa_plugin_sdk::summary_files`) and works out, on this server only:
a retirement projection under three return scenarios, contribution room, a
withdrawal order, a federal tax estimate against what has been paid, and a
checklist of dated tax tasks. Information only, not tax or financial advice.

| | |
|---|---|
| Archetypes | Planner, Advisor |
| For | adults only (a child never has it) |
| Scope | household |
| Data class | sensitive (everything stored) |
| Services | `store`, `files`, `tasks`, `bus` |
| Publishes | `finance.plan.updated` (class `personal`, empty payload) |
| Subscribes | `schedule.retirement-tax-planner.daily` |
| Views | `home`, `projection`, `room`, `withdrawal_order`, `tax_estimate`, `checklist`, and the five `financial_*` views of the summary file module |
| Summary fields | `status`, `plan_state` (words only) |

## Where the arithmetic is

| Module | What | Worked examples in |
|---|---|---|
| `src/projection.rs` | Year-by-year balances, three scenarios, how long money lasts | its tests |
| `src/tax.rs` | Bracket tax in cents, deductions, comparison with payments | its tests |
| `src/room.rs` | Contribution room by person, catch-up by age | its tests |
| `src/order.rs` | Withdrawal order | its tests |

Each test writes its inputs, every step and the result in a comment, with
invented round numbers (a synthetic pack for the year 2030, `pack::testing`).

## Who is in the plan

The first time the plugin runs for a household it adds the household's
adults, by name, from `members.list` (the `members` service, which an admin
approves). It also remembers any other adult who opens it. A child is never
added. Someone taken out on the home screen is not added back.

## The tax data pack

`assets/us-federal-tax-2026.json` holds every yearly figure, with the IRS
pages each came from (DECISIONS 616). The host reads it for the plugin
(`packs.get`) and checks it against the data pack schema. It ships
**unreviewed**: `reviewed_by` and `reviewed_on` are `null`. Until an
administrator checks it and
records their member id and the date, the tax estimate and the contribution
room show an explanation and no figure. To review: open each source in the
header, check every figure, set `reviewed_by` and `reviewed_on`, install
again. Each January a task asks for the review of the new year's pack.

## Scenario tests

Scenario files cannot swap the pack, so they cover the unreviewed path and
the shipped pack's payment dates. Steps that read or write a summary file
run as `viewer: system`, because the scenario host hides private household
records from a member (DECISIONS 631). Screens for a reviewed pack are
tested in `src/views_tests.rs`.
