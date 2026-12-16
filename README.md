# sumi

GitHub issueを裏側に使う、個人用の速いtodoアプリ。名前は「済み」から。
[GPUI](https://gpui.rs/) と [GPUI Kit](https://github.com/longbridge/gpui-kit) で作っている。

いまはissueの一覧を読み取って表示する段階。追加した内容は「未送信」と表示するだけで、保存も送信もされない。
対象のリポジトリは `guan/todos`。環境変数 `SUMI_REPO`（`owner/name`）で変えられる。
コンセプトと決定事項は [docs/CONCEPT.md](docs/CONCEPT.md) を参照。

## Macで動かす

### 1. 準備（初回のみ）

1. Command Line Toolsを入れる（Xcode本体はなくてもよい）

   ```bash
   xcode-select --install
   ```

2. [rustup](https://rustup.rs/) でRustを入れ、ターミナルを開き直す

   ```bash
   curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
   ```

3. [GitHub CLI](https://cli.github.com/) を入れてログインする（`gh auth login`）

### 2. 取得して実行

```bash
gh repo clone guan/sumi && cd sumi && cargo run
```

初回は依存ライブラリをすべてビルドするため時間がかかる。2回目以降は速い。

### 3. 確認すること

- [ ] 「sumi」というウィンドウが開く
- [ ] Inbox / Open / 完了 にissueが並び、「再読み込み」で取り直せる
- [ ] 日本語を変換して入力できる
- [ ] 変換を確定するEnterでは追加されず、その次のEnterで追加される
- [ ] 「追加」ボタンでも追加でき、続けて入力できる
- [ ] ウィンドウを閉じるとアプリが終了する

## 開発

```bash
cargo fmt --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
```

テストは画面のない環境でも動く。

Macでは、`gpui-kit` のdriver機能で実際の画面を操作して撮影できる。

```bash
printf 'wait 5000\nscreenshot /tmp/sumi.png\nquit\n' | GPUI_KIT_DRIVER=stdin cargo run --features gpui-kit/driver
```

Macでのビルド確認は、GitHubのActionsから `check` を手動で実行する。
privateリポジトリではActionsの利用枠を消費するため、自動では実行しない。
