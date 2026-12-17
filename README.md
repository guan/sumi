# Sumi

A small, fast todo app for developers, backed by GitHub issues, for Mac and Windows. The name comes from the Japanese 済み (*sumi*, "done") and 墨 (*sumi*, "ink").
Built with [GPUI](https://gpui.rs/) and [GPUI Kit](https://github.com/longbridge/gpui-kit).

[Website](https://guan.github.io/sumi/) · [Download](https://github.com/guan/sumi/releases/latest)

You can list, add, edit, complete and reopen todos, and move them between Inbox and Open. Every change goes straight to GitHub: adding creates an issue with the `inbox` label, moving to Open removes that label, and completing closes the issue.
A todo that could not be sent is marked as unsent and kept on disk until you resend it.
The last list is cached on disk (titles and labels, not bodies), so it appears immediately at startup and stays readable while GitHub is unreachable.
In a window at least 800 points wide, the GitHub page of the selected todo is shown next to the list. See [The page next to the list](#the-page-next-to-the-list).
On the first run you choose the repository that holds your todos, and the settings (Cmd-, or Ctrl-, on Windows) change it later. The `SUMI_REPO` environment variable (`owner/name`) overrides that choice.
See [docs/CONCEPT.md](docs/CONCEPT.md) (in Japanese) for the concept and design decisions.

## The page next to the list

This is the real GitHub page, in the web view of the OS (WebKit on a Mac, WebView2 on Windows). `Enter` moves the keyboard into it, `Esc` returns to the list, and `r` refreshes it.

- For a private repository, log in to GitHub there once. The web view has its own login: Sumi never gives it the token used for the list
- The last five pages stay open, so going back to one is immediate
- The web view also keeps pages on disk. A page is loaded again when GitHub says that the todo has changed, or when you refresh it. Windows always asks GitHub whether its copy is current
- The list is read again at the start, with its reload button, and when you come back to the window after 5 minutes or more. A page with a comment that you have not sent yet is left alone until you send or clear it
- On a Mac, the pages of all open todos are read ahead, four at a time, after the list has loaded. The line at the bottom of the window shows the progress. Pages that have not changed are skipped. As with any visit, GitHub may mark notifications about those issues as read
- The header, the repository tabs and the footer of GitHub are hidden on issues. Other pages keep them
- Links to other sites open in your browser

## Install with Cargo

With [Rust](https://rustup.rs/), you can build Sumi yourself. Your system does not warn about an app built this way, unlike the [downloads](https://github.com/guan/sumi/releases/latest), which are not signed with a paid certificate:

```bash
cargo install --locked --git https://github.com/guan/sumi
```

Then run `sumi`. This needs the Command Line Tools on a Mac, or the Visual Studio C++ build tools on Windows.

## Languages

Sumi is in English and Japanese, and follows the language set in the OS unless you choose one in the settings. The `SUMI_LANG` environment variable (`en` or `ja`) overrides both.

The settings (Cmd-, or Ctrl-,) also have the theme: system, light or dark. GitHub pages follow it if your GitHub theme is set to sync with the system. The rest of the settings:

- Text size, for the list and the GitHub pages
- Reading pages ahead, on or off (Mac only)
- Account: log in with another one, or log out. Logging out removes the login, the login of the page next to the list, and the saved lists and pages. Todos that were not sent yet stay. A login of the GitHub CLI itself is left alone, but not used until you ask for it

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
- [ ] Coming back to the window after 5 minutes fetches them too, and keeps a half written comment in the page
- [ ] From the second start on, the previous list appears immediately and is then updated
- [ ] `Esc` moves to the list, `j` / `k` move the selection, `1` / `2` / `3` switch views, and `n` returns to the input
- [ ] `x` or a click on the circle completes a todo, and reopens it in the Done view
- [ ] `m` moves a todo from Inbox to Open, and back
- [ ] Without a login, the guide appears, and the list follows after logging in with the browser or `gh auth login`
- [ ] The first run asks for a repository, warns about public ones, and remembers the choice. The settings (Cmd-,) change it
- [ ] The theme and language in the settings apply at once and are kept after a restart. The title bar and the page follow the theme
- [ ] The text size changes the list and the page
- [ ] After logging out, the guide stays, also after a restart, and the page asks for a login again
- [ ] `e` edits the title in place (`Enter` saves, `Esc` cancels), including through the IME, and `o` opens the issue in the browser
- [ ] The page of the selected todo appears on the right, after logging in there once. `Enter`, `Esc` and `r` work, and Cmd-C and Cmd-V work in its text fields
- [ ] Going back to a page is immediate, and after a restart an unchanged page appears without waiting for GitHub (on a Mac)
- [ ] On a Mac, a line at the bottom shows pages being read ahead, and disappears when done
- [ ] In a narrow window, only the list is shown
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
