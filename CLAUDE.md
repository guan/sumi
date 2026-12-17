# Sumi

GitHub issueを裏側に使う、個人用の速いtodoデスクトップアプリ（Rust + GPUI）。

**作業を始める前に [docs/CONCEPT.md](docs/CONCEPT.md) を読む。** 目的、決定事項とその理由、現在地、次の作業が書いてある。
方針を変えたり作業が進んだりしたら、同じ変更の中で `docs/CONCEPT.md` も更新する。

## 言語

- コミットログ、コード中のコメント（設定ファイルを含む）、`README.md` はすべて英語で書く
- アプリの画面に出す文言は `locales/app.yml` に英語と日本語の両方を書き、コードでは `tr!` で使う

## コマンド

- 実行: `cargo run`
- 確認: `cargo fmt --check && cargo clippy --all-targets --locked -- -D warnings && cargo test --locked`

## 注意

- UIは `gpui-kit` だけに依存する。GPUI本体も `gpui_kit::` から使い、`gpui` を直接追加しない。例外は右側のGitHubのページ（`src/web/`）で、Macは `objc2-web-kit`、Windowsは `wry` を使う
- `gpui-kit` は新しく、学習済みの知識や古い記事（`gpui-component` 時代のもの）と違うことがある。APIは `~/.cargo/registry/src/*/gpui-kit-*` などのソースか、公式リポジトリの `examples/` で確かめる
- 対象はMacとWindows。片方でしか動かないコードは `cfg` で分ける
- 画面の動作は `#[gpui_kit::test]` で確認できる。見た目はdriver機能の撮影（READMEの「Development」）で、日本語入力は実機で確認する
- `guan/todos` は実際に使っているtodo。テストで書き込まない。issueの題名や内容をこのリポジトリに書かない
