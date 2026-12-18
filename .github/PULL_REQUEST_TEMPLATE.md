## What this changes


## How it was tested

- System and version:
- Commands run:

## Checklist

- [ ] `cargo fmt --all --check` and `cargo clippy --workspace --all-targets` are clean
- [ ] `cargo test --workspace -- --test-threads=1` passes
- [ ] No network code outside the pilot crate, and no tracking
- [ ] No window title or text from a real app is printed, logged or saved by a test or a bench
