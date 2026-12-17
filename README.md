# Sumi

A small, fast todo app for developers, backed by GitHub issues, for Mac and Windows. The name comes from the Japanese 済み (*sumi*, "done") and 墨 (*sumi*, "ink").
Built with [GPUI](https://gpui.rs/) and [GPUI Kit](https://github.com/longbridge/gpui-kit).

[Website](https://guan.github.io/sumi/) · [Download](https://github.com/guan/sumi/releases/latest)

You can list, add, edit, complete and reopen todos, and move them between Inbox and Open. Every change goes straight to GitHub: adding creates an issue with the `inbox` label, moving to Open removes that label, and completing closes the issue.
A todo that could not be sent is marked as unsent and kept on disk until you resend it.
The last list is cached on disk (titles and labels, not bodies), so it appears immediately at startup and stays readable while GitHub is unreachable.
On the first run you choose the repository that holds your todos, and Cmd-, (Ctrl-, on Windows) changes it later. The `SUMI_REPO` environment variable (`owner/name`) overrides that choice.
See [docs/CONCEPT.md](docs/CONCEPT.md) (in Japanese) for the concept and design decisions.

## Install with Cargo

With [Rust](https://rustup.rs/), you can build Sumi yourself. Your system does not warn about an app built this way, unlike the [downloads](https://github.com/guan/sumi/releases/latest), which are not signed with a paid certificate:

```bash
cargo install --locked --git https://github.com/guan/sumi
```

Then run `sumi`. This needs the Command Line Tools on a Mac, or the Visual Studio C++ build tools on Windows.

## Languages

Sumi is in English and Japanese, and follows the language set in the OS. On a Mac you can also set it for Sumi alone in System Settings > General > Language & Region > Applications. The `SUMI_LANG` environment variable (`en` or `ja`) overrides both.

To add a language, add its texts to `locales/app.yml`, its code to `LANGUAGES` in `src/language.rs`, and, for the Mac, `CFBundleLocalizations` in `scripts/bundle-mac.sh`. The tests check that nothing is missing.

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

3. Start the app and follow the guide to log in. A login with the [GitHub CLI](https://cli.github.com/) (`gh auth login`) is picked up automatically

### 2. Clone and run

```bash
gh repo clone guan/sumi && cd sumi && cargo run
```

The first build takes a while because it compiles every dependency. Later builds are fast.

### 3. What to check

- [ ] A window titled "Sumi" opens, in the language set in the OS
- [ ] Issues appear under Inbox / Open / Done, and the reload button fetches them again
- [ ] From the second start on, the previous list appears immediately and is then updated
- [ ] `Esc` moves to the list, `j` / `k` move the selection, `1` / `2` / `3` switch views, and `n` returns to the input
- [ ] `x` or a click on the circle completes a todo, and reopens it in the Done view
- [ ] `m` moves a todo from Inbox to Open, and back
- [ ] Without a login, the guide appears, and the list follows after logging in with the browser or `gh auth login`
- [ ] The first run asks for a repository, warns about public ones, and remembers the choice. Cmd-, changes it
- [ ] `e` edits the title in place (`Enter` saves, `Esc` cancels), including through the IME, and `o` opens the issue in the browser
- [ ] An added todo appears in the Inbox, and `#dev` becomes a label if the repository has it
- [ ] With the network off, an added todo is marked as unsent, survives a restart, and can be resent with `Enter` or edited with `e`
- [ ] The colors follow the system light / dark appearance
- [ ] Japanese text can be entered through the IME
- [ ] The Enter that confirms an IME conversion does not add the todo; the next Enter does
- [ ] You can keep typing right after adding a todo
- [ ] Closing the window quits the app

## Logging in

The app uses the first of these that it finds:

1. The `GITHUB_TOKEN` environment variable
2. A login with the browser, kept in the OS keychain. After an update, macOS asks whether Sumi may use it: enter the password of your Mac and choose **Always Allow**
3. The GitHub CLI (`gh auth token`)

Logging in with the browser uses the `sumi-todo` GitHub App, which can only read and write issues in the repositories it is installed on. To use your own app instead:

1. Open the [prefilled registration form](https://github.com/settings/apps/new?name=my-sumi&url=https://github.com/guan/sumi&public=false&webhook_active=false&issues=write), check **Enable Device Flow**, and create the app. No client secret is needed
2. Put the client ID and the app's name in its URL (`github.com/apps/<name>`) in `CLIENT_ID` and `APP_SLUG` in `src/auth.rs`. Neither is secret

## Install as an app

On a Mac, build `Sumi.app` and copy it to Applications:

```bash
./scripts/bundle-mac.sh && cp -R target/Sumi.app /Applications/
```

The script also makes a zip for releases. The app is not notarized by Apple, so macOS blocks a downloaded copy at first: open it once, then allow it in System Settings > Privacy & Security.

On Windows, build `target/Sumi-<version>-windows-x64.zip`. This needs Python, and Rust with the Visual Studio C++ build tools:

```powershell
./scripts/bundle-windows.ps1
```

The exe is not signed, so Windows may warn about a downloaded copy: choose More info, then Run anyway.

The icon is drawn by `assets/icon.swift`. `assets/sumi.ico` holds the same drawing for Windows.

## Website

`site/` is the website at https://guan.github.io/sumi/, deployed by the `pages` workflow when it changes on `main`. It is plain HTML with no build step:

```bash
python3 -m http.server -d site
```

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

To check both systems in CI, run the `check` workflow manually from GitHub Actions. It also uploads the Windows zip for a release.

## License

[MIT](LICENSE). The downloads include the licenses of the software that Sumi uses.
