# Shopper

A need ("a gift for a 10-year-old who likes robotics, under 50") becomes a
shortlist with reasons. Gift mode reacts to `event.birthday.upcoming`;
bargain mode keeps the prices the member saw next to a target price; a
child keeps a wish list.

| | |
|---|---|
| Archetype | Shopper |
| For | everyone (a child sees the wish list only) |
| Scope | member |
| Data class | personal (gift needs also `private`) |
| Services | `store`, `tasks`, `bus`, `decide` (`research`, `classify`) |
| Publishes | `purchase.planned`, `purchase.made` |
| Subscribes | `event.birthday.upcoming`, `decide.result` |
| Views | `home`, `need`, `bought` |
| Summary fields | `status`, `open_needs`, `next_needed_by` |

## The rule that matters: no names go out

Every question for `decide` is built by `src/outbound.rs` from an age,
cleaned interests, a budget band, a category from a fixed list and the kind
of thing wanted. Typed text keeps only plain lowercase words and drops
capitalised words, anything that matches the need's label, and anything
that looks like an email, link or number. The member can see the exact
question before it is sent (and afterwards). Tests:
`outbound::tests::no_person_label_plan_name_or_member_entered_name_reaches_a_question`,
`research::tests::no_person_label_plan_name_or_member_entered_name_reaches_research_arguments`,
and `tests/research.json`. See DECISIONS 520 to 529.

## Without AI

`decide` may answer `unavailable`: the member adds ideas and prices by hand
and everything else works. Prices are always "found on <date>", never
promised.

## Layout

See the table at the top of `src/lib.rs`. Scenario tests are in `tests/`;
run them with `cargo run -p fa-cli -- plugin test plugins/shopper`.
