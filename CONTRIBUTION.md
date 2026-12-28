# Contributing

Bug reports, fixes and improvements are welcome.

## Reporting a problem

Open an issue with the start, destination, vessel settings and what you
expected. For a bad route, add the chart cells you loaded and a screenshot or
the GeoJSON output.

## Making a change

1. For anything large, open an issue first so we can agree on the approach.
2. Keep each pull request to one change.
3. Add a test for a bug fix or new behaviour.
4. Run the checks below.
5. Update `README.md` or `docs/architecture.md` if the behaviour changes.

`docs/architecture.md` explains how a route is planned.

## Checks

```bash
cargo fmt --check
cargo test --all-features
cargo clippy --all-targets --all-features -- -D warnings
cargo clippy --all-targets --no-default-features --features snapshot -- -D warnings
```

If you changed how routes are planned, also plan a few real routes and look at
them on the map. Say in the pull request which ones you tried.

## Using AI

AI tools are encouraged. The same rules apply as for any other code:

- Test it. Run the checks and try the change yourself.
- Read it. You should be able to explain every line you submit.
- Take extra care with anything that decides what blocks a route.

## Style

- Keep code and comments simple.
- Comments say what the code does, in short sentences.
