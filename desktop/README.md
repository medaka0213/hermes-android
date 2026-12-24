# Hermes Desktop Lite（試作）

Windows / Linux 向けの、軽さを優先した Rust ネイティブの Hermes クライアントです（[#23](https://github.com/medaka0213/hermes-android/issues/23)）。
同じ画面が Android でも動きます（[#29](https://github.com/medaka0213/hermes-android/issues/29)、[android/README.md](android/README.md)）。
会話一覧（検索・絞り込み・要対応の表示・名前変更と削除など）と会話履歴の表示、新しい会話、送信・停止・ストリーミング、実行中の方針変更と予約、追加質問と承認への回答ができます。入力欄から画像を添付し、返信の画像を本文の中に小さく表示し、モデル・労力・作業フォルダーを切り替え、サブエージェントと Todo の進捗を見られます。v0.6.0-trial からは、このリポジトリで配布するのはこの Rust 版だけです（Java の Android 版は削除しました）。Java 版 v0.5.0-trial との対応は [docs/rust-migration.md](../docs/rust-migration.md) にあります。

## 構成

| ディレクトリ | crate | 中身 |
| --- | --- | --- |
| `core/` | `hermes-core` | UI に依存しない部分: Gateway との接続（`/api/ws`）、履歴のページ、上限付きキャッシュ、通知の判定（`watch.rs`。Android が使う） |
| `src/` | `hermes-desktop` | iced の画面（`ui.rs`、一覧は `ui/list.rs`、会話は `ui/chat.rs`、設定とテーマは `ui/settings.rs`、タッチ操作は `touch.rs`）、引数（`cli.rs`）、PC 向けの実行ファイル |
| `android/` | `hermes-android` | 同じ画面を Android の GameActivity として動かす入口と APK のビルド |
| `vendor/iced_winit/` | （パッチ） | Android の起動と一時停止・再開のための iced_winit 0.14.1 の修正（[PATCH.md](vendor/iced_winit/PATCH.md)） |
| `vendor/winit/` | （パッチ） | Android のソフトウェアキーボードの文字を IME イベントにする winit 0.30.13 の修正（[PATCH.md](vendor/winit/PATCH.md)） |

## 画面の幅とタッチ操作

- 幅が 640 より狭いと、一覧と会話を 1 画面ずつ出します。会話の「‹ 一覧」か Esc（Android では戻る）で一覧に戻り、一覧のスクロール位置と選択はそのまま残ります。広げると 2 ペインに戻ります
- タッチでは指で 1:1 にスクロールし、はじくと慣性で流れます。指が動いたらタップを取り消し、行や「以前のメッセージを表示」は指で押しやすい大きさにします
- コードブロックや表の上では、指が縦に動けば会話を、横に動けばその中をスクロールします
- DPI と回転に合わせて組み直しても、開いている会話は変わりません。読んでいる位置は会話の下端からの距離で戻すので、幅が変わって行の折り返しが変わると、見えている行が少しずれることがあります

## できること

- Gateway（`/api/ws`、`hermes-gateway-v1`）に直接つなぎ、`session.list`（実行中と保存済みの会話）と `session.transcript` を読む
- 一覧は `sessions.changed` を受けて読み直し、見えている間は `session.active_list` を 10 秒ごとに呼ぶ。名前の変更・ピン留め・アーカイブ・削除は `session.mutate`（版番号が古いと断られたら、返された番号で 1 回だけ送り直す）
- 履歴は Android 版と同じく最新 8 行ずつ読み、ツールだけのページは最大 2 ページ（手動では 8 ページ）先まで読んで本文に届かせる
- 画面に見えている行と前後 1 画面分だけを組み立て、それ以外は実測（未計測なら推定）の高さの空白に置き換える
- 下端に固定したリストに古いページを前へ足すので、読み込み中も表示位置が動かない。最新ページが画面より短いときは、画面が埋まるまで古いページを自動で読む
- 返信ごとの思考・ツール呼び出し・変更ファイルは「思考 · ツール N 件 · 変更 N ファイル」に畳み、開いたときだけ組み立てる（出力は先頭 40 行、保持は 4 KiB まで）。実行中のターンの分は同じ形で返信の上に出し、保存された行が読めたら入れ替える
- コードブロックには言語名と「コピー」を付ける。上に 300 px より多くスクロールすると「↓ 最新へ」を出す
- 発言と返信の下に時刻と操作を出す。「編集」は本文を入力欄へ（未送信の文のあとに）戻し、「再生成」は直前の発言をもう一度送り、「分岐」はその返信までの会話を `session.mutate` の `branch` で作って開く
- 入力欄が `/` で始まる一語ならコマンド（`complete.slash`）、カーソルの語が `@` で始まるならパスなど（`complete.path`）の候補を入力欄の上に出す。`/usage`・`/compact`・`/rollback` はこのアプリが実行し、ほかは `slash.exec`（断られたら `command.dispatch`）。出力は入力欄の上のパネルに出す。コマンドがモデルへの発言として送られることはない
- Markdown の解析結果と会話履歴は上限付きのキャッシュに置く（履歴 8 MiB・12 会話、Markdown 2 MiB・400 件。古いものから捨てる）。Markdown は `view` ではなく更新処理の中で、表示範囲の分だけ解析する
- 描画はソフトウェア（tiny-skia）。`--features wgpu` で GPU 描画に切り替えられる
- 入力欄の「画像」から絵を選んで添付する（Android はドキュメントピッカー、PC はファイルダイアログ）。サムネイルを押すと送信前に外せる。返信の `MEDIA:` は小さなプレビューになり、押すとこれまでどおり全画面（Android）か既定のビューアー（PC）で開く
- 会話の上のチップでモデル（`model.options` / `config.set`）、労力、作業フォルダー（`projects.list` / `session.cwd.set`）を切り替える。狭い画面では縦、広い画面では横に並ぶ
- 実行中のターンの折りたたみにサブエージェントを出し、Todo は「TODO // 完了数」の一行に畳む。履歴に残った呼び出しにも、見ていたサブエージェントを戻す

### PC での操作

- 一覧は 80 件ずつ読み、下端の「以前の会話をさらに読み込む」で先へ進む。検索は表示中の一覧に加えて Gateway にも尋ねる（`session.list` の `query`）。日付ごとに見出しを付け、行の右クリックでメニューを出す。会話との境目をドラッグすると幅が変わり、ダブルクリックで戻る
- 会話の文字はマウスで選び、Ctrl+C でコピーする（ダブルクリックは単語、3 回押すと段落）。複数の発言にまたがってもよい。本文中の `http(s)://` はリンクになる
- コードブロックは言語名のついたものだけ、コメント・文字列・数値・キーワードを色分けする（`highlight.rs`。文法は解析しない）
- 画像とファイルは Ctrl+V での貼り付け（Windows のみ）と、ウィンドウへのドロップでも添付できる
- 「ファイル」から PDF などのファイル（20 MB まで）を添付する。Gateway が保存し、本文にはその場所（`@file:`）が付く
- 「音声入力」で録音し、終えると文字が入力欄に入る（5 分まで）。返信の「読み上げ」で聞ける。文字起こしと音声は Gateway の `stt` / `tts` の設定で作る。Linux では録音に `parecord`・`arecord`・`ffmpeg`、再生に `mpv`・`ffplay` などのどれかが要る
- 「処理」か `/tasks` で、バックグラウンドのプロセスとサブエージェントの状態と出力を見て、止められる
- 発言の「取り消す」か `/undo` で、その発言とそれより後のやり取りを会話から取り除き、発言を入力欄に戻す（変更されたファイルは戻らない）
- 返信を待つ間に「ついでに質問」か `/btw 質問` で、実行を止めずに聞ける。答えは入力欄の上に出て、会話には残らない
- 会話の変化（返信の終わり、承認や質問の待ち）を、その会話を見ていないときに通知する（Linux は `notify-send` があるとき。設定で切れる）。通知を押すとその会話を開くのは Windows のみ
- 文字の大きさ（80〜200%）、一覧の幅、ウィンドウの位置と大きさは `settings.json` に残す
- ショートカットは設定画面に一覧がある
- 字体は PC にあるものから選ぶ（`fonts.rs`）。同梱はしていない

## ビルドと起動

Rust 1.88 以降（iced 0.14 の要件）が必要です。

```sh
cd desktop
cargo build --release   # hermes-desktop と hermes-core（Android 用の hermes-android は含まない）
cargo test
```

```sh
# サインイン画面から（Webapp のユーザー名とパスワード。パスワードは保存しません。次の起動に使うセッションの
# Cookie は、Windows では DPAPI で暗号化し、Linux では本人だけが読めるファイル（0600）に保存します）
target/release/hermes-desktop --url https://hermes.example.com --user NAME

# 同じ PC の Gateway にトークンでつなぐ（トークンは URL に載るので、127.0.0.1 などループバックの Gateway にだけ送る）
target/release/hermes-desktop --url http://127.0.0.1:9120 --token-file "$HERMES_HOME/webapp/session-token"
```

`--metrics FILE.csv` を付けると、会話を開くたびに 1 行（取得・変換・反映・最初の描画までの ms）を追記します。

## 読み込み時間の計測

同じ PC・同じ Gateway・同じ合成データで、既存 Desktop の画面と比べます。実データは使いません。

1. 合成データを作る（固定シードで毎回同じ内容）

   ```sh
   python -I desktop/bench/synth_sessions.py sessions.json
   ```

   | 会話 | メッセージ | ツール呼び出し | 本文 | ツール出力 |
   | --- | --- | --- | --- | --- |
   | `bench_long_301` | 301 | 166 | 28 KB | 611 KB |
   | `bench_short_10` | 10 | 0 | 4.5 KB | 0 |
   | `bench_filler_00`〜`17` | 各 4 | 0 | | |

2. 普段の設定と分けた `HERMES_HOME` を作り、`config.yaml` に `webapp: {enabled: true, host: 127.0.0.1, port: 9321}` を書いて `hermes gateway run` を起動する
3. `$HERMES_HOME/webapp/session-token` の値を `X-Hermes-Session-Token` ヘッダーに付けて、`sessions.json` を `POST /api/sessions/import` に送る
4. このクライアントを計測モードで起動する（長い会話と短い会話を 300 ms 間隔で交互に開き、中央値と p95 を出して終了）

   ```sh
   hermes-desktop --url http://127.0.0.1:9321 --token-file "$HERMES_HOME/webapp/session-token" \
     --bench 24 --bench-sessions bench_long_301,bench_short_10 --bench-cache off   # キャッシュなし
   hermes-desktop ... --bench-cache on                                             # キャッシュあり
   ```

5. 既存 Desktop と同じ描画コード（`hermes webapp` が使う `apps/desktop/dist-webapp`）を、`hermes webapp --no-open --skip-build` の一回用リンクで Chromium に開く。一覧の項目をクリックしてから、その会話の最新の返信の見出しが画面内に描かれる最初のフレームまでを、ページ内の `performance.now()` と `requestAnimationFrame` で測る

どちらも「選択してから、最新の返信が載る最初のフレームまで」を測っています。このクライアントでは選択の処理から、表示を反映したあとの最初の `window::frames()` までです。

### 結果（2026-12-16、Windows 11、同じ PC）

| | 長い会話（301 件） | 短い会話（10 件） |
| --- | --- | --- |
| 既存 Desktop の画面：ページ読み込み直後に開く（各 5 回） | 中央値 257 ms / 最大 273 ms | 中央値 272 ms / 最大 295 ms |
| 既存 Desktop の画面：続けて切り替え（各 12 回） | 中央値 250 ms / 最大 619 ms ※ | 中央値 268 ms / 最大 327 ms |
| このクライアント：キャッシュなし（各 12 回） | 中央値 9.9 ms / p95 12.4 ms | 中央値 9.6 ms / p95 11.4 ms |
| このクライアント：キャッシュあり（各 11 回） | 中央値 12.7 ms / p95 13.3 ms | 中央値 16.4 ms / p95 17.5 ms |

中央値と p95 は小さい側から数えた順位（nearest-rank）で、12 回では p95 が最大と同じになります。
※ 619 ms はブラウザを開いて最初の 1 回（画面のコードの読み込みを含む）。

- 既存の画面は会話を開くたびに 220〜330 ms かかり、このクライアントはキャッシュなしでも 13 ms 未満でした（中央値でおよそ 25〜28 倍）。目標の「キャッシュ済みの切り替えで p95 300 ms 以下」を満たしています。
- キャッシュありがキャッシュなしより速くならないのは、どちらも次のフレームを待つ時間が大半だからです。キャッシュは Gateway に問い合わせない分（取得の中央値で長い会話 7.1 ms、短い会話 4.3 ms）を省きますが、その時間はフレームの待ち時間に収まります。
- このクライアントが 1 回に受け取るのは最新 1 ページ（長い会話で約 8 KB）です。
- 起動から会話一覧の描画までは 80〜91 ms（接続 54〜64 ms を含む）でした。
- 既存の画面は Electron ではなく Chromium（Playwright）で測っています。issue の UI Automation による実測（301 件の会話で約 1 秒）はアプリの起動状態や計測の手間も含むので、この表の値とは直接比べていません。

### リリースビルドの実機確認（2026-12-20、win-east02）

`v0.8.0-trial` の Windows / Linux リリースビルドを、win-east02 の Windows 11 と WSL2 Ubuntu 26.04（X11）で確認しました。会話切替は各条件 42 回（各会話 21 回、キャッシュありは初回 miss + 20 hit）で、長い会話のキャッシュあり p95 は Windows 37.4 ms / Linux 31.4 ms、短い会話は 38.6 ms / 31.9 ms でした。起動から一覧の描画までは通常 Windows 135〜181 ms、Linux 76〜152 ms です。

| 指標 | 目標 | Windows | Linux |
| --- | --- | --- | --- |
| 長い会話の表示安定後メモリ | 200 MiB 以下（Windows） | 9.21 MiB（スクロール後最大 10.35 MiB） | 参考: 21.25 MiB（最大 24.64 MiB、RSS 30.67 MiB） |
| キャッシュ済み切替 p95 | 300 ms 以内 | 37.4 ms / 38.6 ms | 31.4 ms / 31.9 ms |
| 起動から一覧描画まで | 3 秒以内 | 135〜181 ms（通常） | 76〜152 ms |
| アイドル CPU（マシン全体） | 0.1% 以下 | 0.0082% | 0.0375% |

メモリ・CPU・I/O・利用可能 RAM の 1 秒ごとのプロファイル、指標の定義、スクロール中のピーク、制約と改善案は [docs/device-checks/desktop-rust-win-linux-2026-12-20.md](../docs/device-checks/desktop-rust-win-linux-2026-12-20.md) にあります。
