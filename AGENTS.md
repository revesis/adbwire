# Working agreements

- Use English throughout the repository, including commits, UI strings and logs.
- Keep stock ADB compatibility. Never implement an ADB command interpreter or replay interrupted commands.
- Keep Rust platform independent. Java owns Android service integration and UI. Do not add Kotlin.
- Fail closed on authentication errors. No plaintext downgrade, payload logging, committed keys or embedded credentials.
- Use established libraries. Document architectural decisions, test changes and prefer small reviewable commits.
- Run cargo fmt --all -- --check, cargo clippy --workspace --all-targets -- -D warnings and cargo test --workspace.
- Obtain explicit approval before disruptive device tests. Never change wireless debugging, reboot, switch networks or remove apps as part of a routine test.
- Report host, shell and unprivileged app evidence separately. Never infer Android support from host tests.
