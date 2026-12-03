# Contributing to Open-FF-Wheel

Thanks for helping! The project is early, so please **open an issue before large changes**.

## Especially welcome

- Hardware reports: board revision, motor, what worked and what didn't
- Verification of the pin map in [`docs/hardware/`](docs/hardware/) against real boards (items marked 🔍)
- Scope captures (PWM, current sense, ISR timing) and USB captures from games

## Ground rules

- **Logic goes into `no_std` crates with host tests**, not into board crates. Board crates only implement the `drive-hal` traits and wire up peripherals.
- Test control code against the simulator (`sim/`) before it touches a motor.
- Safety-relevant code (current limits, faults, brake chopper, watchdog) needs a test and a bench report in the PR.
- Keep `protocol` changes versioned.
- Record design decisions in the decision log in [`PLAN.md`](PLAN.md).

## Before you open a pull request

```sh
cargo fmt --all --check
cargo clippy --all-targets -- -D warnings
cargo test
(cd boards/mks-xdrive-mini && cargo clippy --release -- -D warnings && cargo build --release)
```

CI runs the same checks.

## AI assistance

You may use AI tools, but you are responsible for understanding, testing and standing behind everything you submit. Please mention significant AI assistance in the pull request (see the README's AI disclaimer).

## Licence

By contributing you agree that your contribution is licensed under the [MIT License](LICENSE).
