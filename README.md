# Hermes Android

[![Android CI](https://github.com/medaka0213/hermes-android/actions/workflows/android.yml/badge.svg?branch=main)](https://github.com/medaka0213/hermes-android/actions/workflows/android.yml) · [APK とデスクトップ版を入手](https://github.com/medaka0213/hermes-android/releases) · [足りない機能と今後の順番](docs/rust-migration.md)

[Hermes Agent](https://github.com/NousResearch/hermes-agent) の非公式クライアント **Hermes Lite** です。Rust で書いた 1 つの画面（[iced](https://github.com/iced-rs/iced)）が、Android（9 以上、64 ビット ARM）と Windows・Linux で動きます。Hermes Gateway に直接つなぎ、会話を読み、送り、追加質問や承認に答え、通知を受け取れます。Chrome、WebView、PC 側の中継は使いません。

> **Java 版（v0.5.0-trial まで）を使っている方へ:** Rust 版は別のアプリ（`io.github.medaka0213.hermes.lite`）として入ります。[移る手順](#java-版から移る) に沿って入れ替えてください。

## できること・まだできないこと

- **できる**: Webapp のパスワードでのサインイン（ログイン状態を端末に保存し、次の起動は入力なし）、ログアウトと保存した接続先の削除、実行中と保存済みの会話の一覧（ほかの端末の変更も反映）、検索と絞り込み、未読・失敗・実行中・要対応の表示、会話の名前変更・ピン留め・アーカイブ・削除・プロジェクト移動、プロフィールの切り替え、新しい会話、会話履歴の表示（Markdown・表・コードのコピー、思考・ツール実行・変更ファイルの折りたたみ、返信の画像の小さなプレビュー）、送信と返信のストリーミング、停止、実行中の方針変更（steer）と次のターンの予約、追加質問と承認への回答、下書きの保持、入力欄からの画像・PDF などのファイルの添付、音声入力と返信の読み上げ、ほかのアプリから共有したテキストの取り込み（Android）、モデル・労力・作業フォルダーの切り替え、サブエージェントと Todo の進捗、バックグラウンドのプロセスとサブエージェントの確認と停止、切断時の自動再接続、リンクをブラウザで開く、狭い画面では 1 画面ずつ・広い画面では 2 ペイン、指でのスクロールと慣性、日本語入力、コピー・貼り付け・範囲選択、メッセージごとの時刻・コピー・編集・再生成・分岐、発言の取り消し（それより後のやり取りも取り除く）、返信を待つ間のついでの質問、`/` コマンドと `@` パスの補完、使用量の表示・会話の圧縮・ロールバック、通知（Android。返信・追加質問・承認待ち・失敗）、テーマの切り替え（システム／ライト／ダーク）、TalkBack（Android）

Java 版 v0.5.0-trial の機能は Rust 版に入っています。実機（AQUOS）での確認は [docs/rust-migration.md](docs/rust-migration.md) と [#34](https://github.com/medaka0213/hermes-android/issues/34) にあります。

## Java 版から移る

Java 版（`io.github.medaka0213.hermes.trial`）と Hermes Lite は別のアプリなので、設定は引き継がれません。下書きや通知の設定はもう一度行います。会話はサーバーにあるので、そのまま読めます。

1. [Releases](https://github.com/medaka0213/hermes-android/releases) の `hermes-lite-X.Y.Z-trial.apk` をインストールします（Java 版は残ったままです）。
2. 起動して、Java 版で使っていたのと同じサーバーの URL・ユーザー名・パスワードでサインインします。
3. 通知を使っていた場合は、一覧の上の **設定** から **受信を始める** を押し、通知を許可します。
4. Java 版を開いて通知の受信を止め、**ログアウト** してから、Java 版をアンインストールします。止めずに両方を残すと、同じ出来事が 2 回通知されます。
5. Obtainium を使っている場合は、下の [自動更新](#github-releases-から自動更新するobtainium) の設定で Hermes Lite を追加し、Java 版の項目を削除します。

## スマホで始める（Android）

1. [Releases](https://github.com/medaka0213/hermes-android/releases) から `hermes-lite-X.Y.Z-trial.apk` をダウンロードしてインストールします。Android 9 以上の 64 ビット ARM（arm64-v8a）端末が対象です。チェックサムは同じリリースの `SHA256SUMS` で確認できます。
2. 起動するとサインイン画面です。**サーバーの URL**（例：`https://hermes.example.com`。ホスト名だけでも HTTPS になります）、Webapp の **ユーザー名** と **パスワード** を入力して **サインイン** を押します（キーボードの「完了」でも同じです）。パスワードは保存しません。サインインの状態（接続先・ユーザー名・セッションの Cookie）は、Android Keystore の鍵で暗号化してアプリの中に保存するので、次の起動では入力なしでつながります。サーバー側で期限が切れたら、もう一度パスワードを入力します。
3. 会話一覧から会話を選びます。縦持ちでは会話の左上の「‹ 一覧」か戻るキーで一覧へ戻ります。メッセージを約 0.5 秒押し続けると本文をコピーします。返信の中のリンクはタップするとブラウザで開きます。返信の画像は本文の中に小さなプレビューで出て、タップすると全画面（ピンチやダブルタップで拡大）になります。読み込み中と失敗したときは **画像を開く** / **再読み込み** が出ます。一覧の上の検索欄は、題名・返信の書き出し・作業場所・モデルから絞り込みます。**実行中・要対応**（承認や回答を待つ会話は「要対応」）と **ピン留め** でも絞り込めます。行の「…」（スマホは長押しでも）から、名前の変更、ピン留め、アーカイブ、削除ができます。実行中の会話は、停止してから削除します。
4. 会話の下の欄に入力して **送信** します。**画像** から画像を添付でき、サムネイルを押すと送信前に外せます。画像だけの送信もできます。**ファイル** からは PDF などのファイル（20 MB まで）を添付できます。**音声入力** は、録音を終えると文字にして欄に入れます（初回にマイクの許可を聞かれます。送信はしません）。**処理** で、バックグラウンドのプロセスとサブエージェントの出力を見て止められます。欄の上でモデル・労力・作業フォルダーを切り替えられます。実行中のターンにはサブエージェントと Todo の進み具合が出ます。改行はそのまま送れます（PC では Enter が送信、Shift+Enter が改行）。返信中は欄が空で画像もなければ **停止**、文章だけなら **方針変更**（実行中の返信に伝える）と **予約**（次のターンに送る）と **ついでに質問**（実行を止めずに答えだけを聞く。会話には残らない）、画像が付いていれば **予約** になります。一覧の上の **＋ 新しい会話** で会話を作ります。送信できたか確認できないまま切断したときは、入力欄に文章が残るだけで自動では再送しません。
5. 追加質問と承認待ちは、入力欄の上にカードで出ます。追加質問は選択肢を押すか（複数選べる質問は選んでから **選択を送信**）、下の欄に書いて **回答** します。承認は、内容・接続先・作業場所を確かめて **今回のみ許可** か **拒否** を選びます。内容を表示できない依頼は許可できないので、PC で確認してください。
6. 一覧の上の **ログアウト** でサインインを終わります（サーバー側のセッションも取り消し、接続先とユーザー名は残します）。サインイン画面の **保存した接続先を削除** で、接続先とユーザー名も消します。共有の端末ではログアウトしてください。
7. 通知を受け取るには、一覧の上の **設定** から **受信を始める** を押します（Android 13 以降は、初回に通知の許可を聞かれます）。アプリを閉じていても、返信が届いたとき、追加質問や承認を待つとき、返信に失敗したときに知らせ、通知を押すとその会話が開きます。受信中は常駐の通知が出ます。ロック画面には種類だけを表示します。端末を再起動したあとは、アプリを一度開くと受信を再開します。

画面と操作の詳細は [desktop/android/README.md](desktop/android/README.md) にあります。

## PC で始める（Windows・Linux）

1. [Releases](https://github.com/medaka0213/hermes-android/releases) から入手します。
   - Windows: `hermes-desktop-X.Y.Z-trial-windows-x86_64.msi` を実行します。管理者権限は不要で、実行したユーザーの `%LOCALAPPDATA%\Programs\Hermes Lite` に入り、スタートメニューに「Hermes Lite」ができます。新しい MSI を実行すると上書き更新され、削除は「設定」→「アプリ」から行います。コード署名していないため、Windows の警告が出ることがあります。
   - Linux（glibc 2.35 以降）: Debian / Ubuntu 系は `hermes-desktop-X.Y.Z-trial-linux-x86_64.deb` を `sudo apt install ./hermes-desktop-X.Y.Z-trial-linux-x86_64.deb` でインストールします（ダブルクリックでも入れられます）。アプリ一覧に「Hermes Lite」が追加され、署名付き APT リポジトリ（`/etc/apt/sources.list.d/hermes-desktop.sources`）も登録されるため、以後は `sudo apt update && sudo apt upgrade` や OS のソフトウェア更新で自動更新されます。削除は `sudo apt remove hermes-desktop`（リポジトリ設定まで消す場合は `purge`）で、保存した設定とサインイン情報は残ります。それ以外のディストリビューションは `hermes-desktop-X.Y.Z-trial-linux-x86_64.tar.gz` を展開します。
     APT リポジトリの公開鍵フィンガープリント: `3BC42C8CABBE9816131A81F7FB0B5EA5DECA95AD`
2. 起動し（Windows はスタートメニュー、`.deb` で入れた Linux はアプリ一覧の「Hermes Lite」または `hermes-desktop`、tar.gz で展開した Linux は展開先のフォルダーで `./hermes-desktop`）、サインイン画面で URL・ユーザー名・パスワードを入力します。`--url` と `--user` で入力欄を埋めておけます。サインインの状態は、Windows ではユーザーのデータ保護（DPAPI）で暗号化して `%APPDATA%\Hermes Lite\login` に、Linux では本人だけが読めるファイル（`~/.config/hermes-lite/login`、0600）に保存します。パスワードは保存しません。

   ```sh
   hermes-desktop --url https://hermes.example.com --user NAME
   # 同じ PC の Gateway ならトークンでも（トークンは URL に載るので、ループバックの Gateway だけ）
   hermes-desktop --url http://127.0.0.1:9120 --token-file "$HERMES_HOME/webapp/session-token"
   ```

引数と計測の方法は [desktop/README.md](desktop/README.md) にあります。

## 接続の条件

- `hermes-gateway-v1`（`/api/ws`）に対応した Gateway が必要です。サインインには `/auth/password-login`、`/api/webapp/socket-ticket`、`/api/ws` を同じ接続先で使います。
- [公式の設定手順](https://hermesagent.com/docs/user-guide/features/webapp-auth) に従って、信頼できる LAN / VPN 内で HTTPS とパスワード認証（`basic`）を使ってください。パスワード認証だけの Webapp を直接インターネットに公開しないでください。SSO 専用、トークン専用、認証プロキシによる別サイトへの転送には対応していません。
- 音声入力と読み上げは Gateway の `stt` と `tts` の設定を使います（`/api/audio/transcribe`、`/api/audio/speak`）。録音は Gateway に送ります。
- HTTP は同じ PC（`127.0.0.1` など）の Gateway にだけ使えます。
- 一覧には実行中（`scope: live`）と保存済み（`scope: stored`）の会話をそれぞれ最大 80 件、ピン留めを先頭に新しい順で出します。検索と絞り込みはこの範囲が対象です。一覧は Gateway の `sessions.changed` を受けて読み直し、実行中・要対応の状態は、一覧が見えている間だけ 10 秒ごとに `session.active_list` で確かめます。会話を開くと最新のページから読み、上へスクロールすると古いページを読みます。開いた会話は `session.resume` で購読し、返信を受信した部分から表示します。

## GitHub Releases から自動更新する（Obtainium）

[Obtainium](https://github.com/ImranR98/Obtainium) を使うと、Releases の新しい版を検知して上書き更新できます（同じ配布署名で署名しています）。

1. Obtainium の **アプリを追加** で以下を入力します。
   - **アプリのソース URL**: `https://github.com/medaka0213/hermes-android`
   - **プレリリースを含める**: **ON**（`vX.Y.Z-trial` はプレリリースとして配信されます）
   - **APK フィルター**: `hermes-lite-.*\.apk$`
2. または **インポート / エクスポート → アプリ JSON をインポート** に以下を貼り付けます。

```json
{
  "id": "io.github.medaka0213.hermes.lite",
  "url": "https://github.com/medaka0213/hermes-android",
  "author": "medaka0213",
  "name": "Hermes Lite",
  "additionalSettings": "{\"includePrereleases\":true,\"fallbackToOlderReleases\":true,\"apkFilterRegEx\":\"hermes-lite-.*\\\\.apk$\"}"
}
```

Java 版を Obtainium で入れていた場合、その項目（フィルター `hermes-android-.*\.apk$`）は新しいリリースに合う APK を見つけず、v0.5.0-trial のままになります。Rust 版は上の設定で別の項目として追加してください。

配布証明書の SHA-256（`apksigner verify --print-certs` で確認）:

```text
1007eb2a288317257e06cc7e2ce5e7407a188a0676e979c44676b0fc33c1d791
```

## ビルドとテスト

```sh
cd desktop
cargo test --locked
cargo build --release --locked   # target/release/hermes-desktop
```

Android の APK は `desktop/android/build-apk.sh` で作ります（Rust の `aarch64-linux-android` ターゲット、cargo-ndk、Android NDK・SDK、Java 17 以降が必要です）。手順は [desktop/android/README.md](desktop/android/README.md) にあります。ローカルビルドは署名が違うため、配布版に上書きできません。

## 配布

[GitHub Actions](.github/workflows/android.yml) は `main` への push・Pull Request・手動実行・`v*` タグで APK を作り、パッケージ名・デバッグ可能・arm64-v8a のライブラリを検査して、Actions の成果物として 14 日間保存します。PC 版のテストは [Desktop CI](.github/workflows/desktop.yml) です。

`desktop/android/apk/build.gradle` の `versionName` に合わせた `vX.Y.Z-trial` または `vX.Y.Z-trial.N` タグを push すると、Windows・Linux 版もビルドし、検査済み APK に配布専用の署名を付けて、APK・PC 版・`SHA256SUMS` を GitHub Releases にプレリリースとして掲載します。

メンテナー向け：次回は `desktop/android/apk/build.gradle` の `versionCode` と `versionName` を上げ、`main` の CI 成功後に対応するタグを作成します。署名は `v*` タグだけに限定した `trial-release` 環境の `TRIAL_KEYSTORE_B64`（専用 PKCS#12、alias `trial`）と `TRIAL_KEYSTORE_PASSWORD` を使います。署名ジョブはプロジェクトをチェックアウトせず、証明書の指紋が一致しない場合は配布しません。
