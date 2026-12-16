# sumi

A fast, personal todo app backed by GitHub issues. The name comes from the Japanese 済み (*sumi*, "done").
Built with [GPUI](https://gpui.rs/) and [GPUI Kit](https://github.com/longbridge/gpui-kit).

You can list, add, edit, complete and reopen todos, and move them between Inbox and Open. Every change goes straight to GitHub: adding creates an issue with the `inbox` label, moving to Open removes that label, and completing closes the issue.
A todo that could not be sent is marked 未送信 (unsent) and kept on disk until you resend it.
The last list is cached on disk (titles and labels, not bodies), so it appears immediately at startup and stays readable while GitHub is unreachable.
It uses `guan/todos` by default. Set the `SUMI_REPO` environment variable (`owner/name`) to use another repository.
See [docs/CONCEPT.md](docs/CONCEPT.md) (in Japanese) for the concept and design decisions.

## Running on a Mac

### 1. Setup (first time only)

1. Install the Command Line Tools (the full Xcode is not required)

   ```bash
   xcode-select --install
   ```

2. Install Rust with [rustup](https://rustup.rs/), then reopen the terminal

   ```bash
   curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
   ```

3. Install the [GitHub CLI](https://cli.github.com/) and log in (`gh auth login`)

### 2. Clone and run

```bash
gh repo clone guan/sumi && cd sumi && cargo run
```

The first build takes a while because it compiles every dependency. Later builds are fast.

### 3. What to check

- [ ] A window titled "sumi" opens
- [ ] Issues appear under Inbox / Open / 完了 (done), and the reload button fetches them again
- [ ] From the second start on, the previous list appears immediately and is then updated
- [ ] `Esc` moves to the list, `j` / `k` move the selection, `1` / `2` / `3` switch views, and `n` returns to the input
- [ ] `x` or a click on the circle completes a todo, and reopens it in the 完了 view
- [ ] `m` moves a todo from Inbox to Open, and back
- [ ] `e` edits the title in place (`Enter` saves, `Esc` cancels), including through the IME, and `o` opens the issue in the browser
- [ ] An added todo appears in the Inbox, and `#dev` becomes a label if the repository has it
- [ ] With the network off, an added todo is marked 未送信, survives a restart, and can be resent with `Enter` or edited with `e`
- [ ] The colors follow the system light / dark appearance
- [ ] Japanese text can be entered through the IME
- [ ] The Enter that confirms an IME conversion does not add the todo; the next Enter does
- [ ] You can keep typing right after adding a todo
- [ ] Closing the window quits the app

## Development

```bash
cargo fmt --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
```

The tests also run in environments without a display.

On a Mac, the `gpui-kit` driver can operate the real window and take screenshots.

```bash
printf 'wait 5000\nscreenshot /tmp/sumi.png\nquit\n' | GPUI_KIT_DRIVER=stdin cargo run --features gpui-kit/driver
```

To check the Mac build in CI, run the `check` workflow manually from GitHub Actions.
It does not run automatically because private repositories consume the Actions quota.
