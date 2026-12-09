# Career and skill coach

An adult path (career and skills) and a child path (skills, in simple words).
An interview becomes a skill plan with small weekly practice tasks, streaks
and milestones. Design notes are in `docs/DECISIONS.md` entries 580 to 594.

```
plugins/career-skill-coach/
├── Cargo.toml          a cdylib depending on fa-plugin-sdk
├── manifest.toml       permissions (store, tasks, bus, decide, log), views, summary
├── src/
│   ├── lib.rs          routes each export; a table of the files
│   ├── skills.rs       the built-in starter plans (suggestions)
│   ├── model.rs        records, milestones, tasks
│   ├── streak.rs       weeks in a row from tasks.list
│   ├── outbound.rs     the only place a question for decide is built
│   ├── research.rs     research and encouragement, decide.result
│   ├── views.rs        home, interview, plan
│   ├── actions.rs      interview, practice, milestones, approval
│   ├── events.rs       the daily check
│   ├── intake.rs       "practised piano 20 minutes"
│   └── summary.rs      summary and report
└── tests/              scenarios: first use, adult plan, child path,
                        schedule, milestones, research, intake, summary
```

Checks: `cargo build -p fa-plugin-career-skill-coach --target wasm32-wasip2 --release`,
then `fa-cli plugin validate` and `fa-cli plugin test` on this folder.

The in-memory scenario host cannot tick a task or hold a guardian relation,
so counting a done task into a streak and a guardian's approval are covered
by unit tests and by the host's own tests (DECISIONS 588, 589).
