# Hermes Lite（Android 版）

Rust 版クライアント（[`desktop/`](../README.md)）の画面を、そのまま Android アプリとして動かします（[#29](https://github.com/medaka0213/hermes-android/issues/29)、[#31](https://github.com/medaka0213/hermes-android/issues/31)）。v0.6.0-trial からは、これがこのリポジトリの Android アプリです（Java 版は削除しました）。
UI は PC 版と同じ iced のコード（`hermes-desktop`）で、この crate は GameActivity の入口（`android_main`）と、Android でしか要らないもの（フォント、画面の余白、クリップボード、リンクを開く、サインインの保存、引数の読み方、通知の受信）だけを持ちます。Java 側は `apk/` の `HermesActivity`（GameActivity を継承し、余白の通知、クリップボード、リンク、Android Keystore、通知の操作を受け持つ）、通知を受信する `WatchService`、通知を組み立てる `Notices` です。

- パッケージ名は `io.github.medaka0213.hermes.lite`。Java 版（`io.github.medaka0213.hermes.trial`）とは別のアプリなので、並べて入れられます
- 会話一覧（検索・絞り込み・要対応の表示・名前変更と削除など）と履歴の表示、新しい会話、送信・停止・ストリーミング、実行中の方針変更と予約、追加質問と承認への回答、通知の受信、入力欄からの画像・ファイルの添付（`ACTION_OPEN_DOCUMENT`）、音声入力（`MediaRecorder`。初回にマイクの許可を聞く）と返信の読み上げ、返信内の画像プレビュー、モデル・労力・作業フォルダーの切り替え、サブエージェントと Todo の進捗ができます。Java 版 v0.5.0-trial との対応は [docs/rust-migration.md](../../docs/rust-migration.md) にまとめています
- 対応 ABI は arm64-v8a のみです
- 配布版は `vX.Y.Z-trial` タグで CI が作ります（[README の「配布」](../../README.md#配布)）。`apk/build.gradle` の `versionName` をタグに合わせます

## ビルド

必要なもの: Rust 1.88 以降、`rustup target add aarch64-linux-android`、[cargo-ndk](https://github.com/bbqsrc/cargo-ndk)、Android NDK（`ANDROID_NDK_HOME`、または `$ANDROID_HOME/ndk` の最新）、Android SDK（platform 35、build-tools 35）、Java 17 以降。

```sh
desktop/android/build-apk.sh     # ライブラリを cargo-ndk で、APK を Gradle で作り、APK のパスを出す
adb install -r desktop/android/apk/build/outputs/apk/debug/HermesLite-debug.apk
```

`build-apk.sh` は `cargo ndk -t arm64-v8a --platform 28 build --release -p hermes-android` で `libhermes_android.so` を `apk/src/main/jniLibs/` に置き、リポジトリの Gradle Wrapper で `desktop/android/apk` を組み立てます。CI（`.github/workflows/android.yml`）も同じスクリプトで APK を作ります。GameActivity の Java 側（`androidx.games:games-activity`）は Gradle が取ってきます。C/C++ 側は android-activity crate がライブラリに組み込むので、cargo-ndk を使わずにビルドするときは `CC_aarch64_linux_android` に加えて `CXX_aarch64_linux_android` も NDK の clang++ に向けます。

## 起動と引数

引数がなければサインイン画面から始まります。PC 版のコマンドラインと同じ引数を、アプリの領域の `files/args` に 1 行 1 つで書いておくと、その設定で起動します。相対パスは `files/` から読みます。

```sh
# 同じ PC の Gateway（webapp.host: 127.0.0.1）にトークンでつなぐ例。トークンは画面にもログにも出さない
adb reverse tcp:9120 tcp:9120
adb shell "run-as io.github.medaka0213.hermes.lite sh -c 'mkdir -p files && cat > files/session-token'" < "$HERMES_HOME/webapp/session-token"
printf '%s\n' --url http://127.0.0.1:9120 --token-file session-token |
  adb shell "run-as io.github.medaka0213.hermes.lite sh -c 'cat > files/args'"
adb shell am start -n io.github.medaka0213.hermes.lite/.HermesActivity
```

`--bench` などの計測用の出力と、起動・会話を開いたときの時間は logcat のタグ `hermes` に出ます（`adb logcat -s hermes`）。使い終わったら `run-as ... rm -f files/args files/session-token` で消してください。

### 実機 QA 用の一時 Webapp

本番の Gateway を使わず、この PC に使い捨ての Webapp を立てて実機からサインインできます。`qa-webapp.sh` は別の HOME と HERMES_HOME で Gateway を起動するので、メッセージング用のトークンや LLM の認証は引き継ぎません（会話は空から始まります）。

```sh
export ADB="adb -s <端末のシリアル>"        # 複数端末や別の adb サーバーがあるときだけ
HERMES_QA_HOST=<この PC の Tailscale アドレス> desktop/android/qa-webapp.sh up
# 表示された URL（http://127.0.0.1:9130）、ユーザー名 qa、パスワードのファイルを使って端末でサインイン
desktop/android/qa-webapp.sh status
desktop/android/qa-webapp.sh down    # 止めて、reverse とパスワードのファイルを消す
```

- 待ち受けは Tailscale などの個別アドレスにします。`127.0.0.1` だけだとパスワードでのサインインが 403 になります。端末からは `adb reverse` で PC の `127.0.0.1` に届きます。HTTP は `127.0.0.1` だけ許されるので、この経路を使います。Gateway は個別アドレスで待ち受けると、同じポートの `127.0.0.1` にも（同じサインインのもとで）待ち受けるので、中継は要りません。`up` はその `127.0.0.1:PORT` が待ち受けていて、パスワードでサインインできること（200）を、個別アドレスと合わせて確かめます。`status` も `127.0.0.1:PORT` の待ち受けとサインインを表示します。
- パスワードの確認はローカルへの直接接続だけです（`http_proxy` などの環境変数は使いません）。初回のパスワード設定が済むまでパスワードのファイルは本来の場所に置かないので、途中で失敗・中断しても次の `up` でやり直せます。
- パスワードは `~/.cache/hermes-android-qa/password`（0600）にだけ置き、表示しません。端末では手で入力してください。
- `.qa` の APK は debuggable ではないので、`adb run-as` で引数ファイルやトークンを置く方法は使えません（この README の上の例は debuggable ビルド向け）。サインインは画面から行います。
- 端末の文字入力は IME の状態に左右されます。日本語入力のままだと `qa` が「くぁ」になり、`:` が `+` になります。英字モードに切り替えてから入力し、`:` は `adb shell input keyevent 75`（Shift なし。Gboard の日本語配列で確認）で送ってください。`input text` の `:` は `+` になります。フィールドのクリアは `input keycombination 113 29` の後に `keyevent 67`。サインインは「サインイン」を押します（Enter では送信されません）。
- 戻るキーを押すとサインイン画面から外れてランチャーに戻るので、サインイン中は戻るキーを使わないでください。

## 画面と操作

- 幅が 640 dp より狭い（縦持ち）ときは一覧と会話を 1 画面ずつ出し、会話の左上「‹ 一覧」か戻るキーで一覧へ戻ります。一覧では前のスクロール位置と選択が残ります。一覧で戻るとアプリを閉じます
- 横持ちなど 640 dp 以上では PC 版と同じ 2 ペインです。回転しても開いている会話は変わりません。読んでいる位置は下端からの距離で戻すため、折り返しが変わる分だけ見えている行がずれることがあります
- 一覧の行の「…」か長押しで、名前の変更・ピン留め・アーカイブ・削除の画面になります。戻るキーで一覧に戻ります。一覧の上の見出し（アカウント・検索・絞り込み）は、一覧と一緒にスクロールします
- アプリが裏にある間は、会話の状態を問い合わせません
- 指で 1:1 にスクロールし、はじくと慣性で流れて減速します。タップは指が 10 dp 以上動いたら取り消します
- コードブロックや表の上で縦に動かしても会話がスクロールします（横に動かしたときだけ、その中が横へ動きます）
- ステータスバー・ナビゲーションバー・キーボードに隠れる分は余白にします
- 入力欄はソフトウェアキーボードで入力できます（日本語の変換中の文字も欄に表示）。キーボードの「完了」はサインインです。戻るキーで閉じたキーボードは、欄をもう一度タップすると出ます
- サインイン画面は、キーボードで狭くなる（横持ちなど）とスクロールし、入力中の欄をキーボードの上に出します
- メッセージを長押し（約 0.5 秒、指を 10 dp 以上動かさない）すると本文をクリップボードにコピーします。長押しのあとに指を離してもタップにはなりません
- 発言と返信の「選択」は、本文を Android の選択画面で開き、一部を選んでコピーできます。入力欄は長押しで「貼り付け」を出し、カーソルの位置に貼り付けます
- 返信の中の `http` / `https` / `mailto` のリンクは、タップ（指を 10 dp 以上動かさない）するとほかのアプリで開きます
- 入力欄は改行できます（キーボードの Enter は改行、送るのは **送信** ボタン）。キーボードが出ている間も、欄と返信はキーボードの上に出ます。下書きは会話ごとにメモリに持ち、端末には保存しません
- ほかのアプリの「共有」からテキストを受け取れます（`text/plain`、8,000 字まで。件名が本文になければ先頭に付けます）。一覧の上にバナーを出し、次に選んだ会話（または新しい会話）の下書きの末尾に入れます。送信はしません
- サインインの状態は `files/login` に、Android Keystore の AES-GCM の鍵で暗号化して保存します（`android:allowBackup="false"`）。パスワードは保存しません。ログアウトするとセッションの Cookie を消し、「保存した接続先を削除」でファイルごと消します

## テーマ

一覧の上の **設定** で、システムに合わせる（既定）／ライト（Field Instrument）／ダーク（Olympus Dark）を選びます。選んだものは `files/settings.json` に保存します。システムのダークモードは、アプリが前面に戻ったときと画面の大きさが変わったときに読み直します。

## 通知

一覧の上の **設定** の「通知」で、受信の開始と停止、本文の表示の切り替え、テスト通知、端末の通知設定を扱います。パスワードでサインインしているときに使えます。

- 受信はアプリとは別のプロセス（`:watch`）のフォアグラウンドサービス（`remoteMessaging`）が、自分の接続で行います。アプリの画面を閉じても続きます。判定の決まりは [`desktop/core/src/watch.rs`](../core/src/watch.rs) にあります
- 実行中の会話は `session.resume` で購読し、見ていない間に終わった会話は `session.events.since` で読みます。`sessions.changed` を受けたときと 2 分ごとに一覧を照合します。切れたら 2 秒から最長 2 分の間隔でつなぎ直し、ping に応答がなくなった接続も切り直します
- 同じ出来事は 1 回だけ知らせます。何を知らせたかは `files/watch.json` に持ち、受信の停止とログアウトで消します
- 開いて見ている会話は知らせません。承認や質問が片付くと、その通知を消します。自分で停止したターンは知らせません
- cron の実行は、報告・質問・承認だけを知らせます。失敗と、`[SILENT]` のように報告なしで終わったものは知らせません（失敗は cron タブに出ます）
- 通知は会話ごとに 1 件で、解除したロックの先では会話名・種類・本文の先頭（240 字まで）、ロック画面では種類だけを出します。会話ごとに別のグループにして、1 回のタップでその会話が開くようにしています
- サインインの状態は、サービスも `files/login` から読みます。サーバーが更新した Cookie は書き戻します。期限が切れたら受信を止めて、サインインを促す通知を出します
- 端末の再起動後は、アプリを開くまで受信しません。省電力（Doze）中は届くのが遅れることがあります

## 返信の画像

返信に `MEDIA:` のローカル画像があると、本文には画像名を出し、下に「画像を開く」を置きます。押すとサインインのまま `/api/media` から読み、全画面で表示します（ピンチ・ダブルタップで拡大、拡大中はドラッグで移動）。サーバーが許可する場所の画像だけが対象です（PNG・JPEG・WebP・GIF、8 MB まで）。

## プロフィール・未読と失敗・プロジェクト

- サーバーに複数のプロフィールがあると、一覧の上に切り替えが出ます。選んだものは `files/profile.json` に保存し、通知の受信もそのプロフィールに切り替わります。サーバー側で複数プロフィール（`gateway.multiplex_profiles`）が無効な場合は、既定以外の会話は開けません
- Gateway は未読や失敗を返さないので、この端末で最後に画面に出したときのメッセージ数を `files/seen.json` に覚え、増えた会話に「未読」を付けます。新しく未読になった会話はイベントを読み、最後のターンが失敗していれば「失敗」にします
- 会話の「…」の「プロジェクトへ移動」で、プロジェクトに入れる・どれにも入れない・作業フォルダーで自動的に決める、を選びます

## TalkBack

iced には支援技術向けの木がないので、アプリが画面の部品を読んで渡します。

- 読み上げが有効な間だけ、画面が変わった 150 ms 後にウィジェットを順にたどり、文・ボタン・入力欄とその位置を集めます（[`desktop/src/access.rs`](../src/access.rs)）。スクロールで隠れた部分は含めません
- `HermesActivity` が描画面の上に同じ数の仮想ビューを置きます（`ScreenNodes`、AndroidX の `ExploreByTouchHelper`）。指でなぞると項目名を読み、ダブルタップするとその中央をタップします
- ボタンは中の文をまとめて 1 項目にします。記号だけのボタン（会話の「…」）には名前を付けています。選択中のもの（絞り込み・テーマ・開いている会話）と、今は押せないもの（空の「送信」など）も伝えます
- 返信の中のリンクは 1 つずつは選べません。リンクを開くには、読み上げを一時的に切ってタップします
- 一覧や会話のスクロールは、2 本指で行います

## Android で足りないもの（winit 0.30 / iced 0.14 の制約）

| 項目 | 状態 | 対処の候補 |
| --- | --- | --- |
| ソフトウェアキーボードからの文字入力（日本語を含む） | GameActivity + GameTextInput で入力する。winit 0.30 がその文字を捨てるので、[`vendor/winit`](../vendor/winit/PATCH.md) にパッチを当てて iced の IME イベントにする。キーボードがバッファの途中（キャレットより前）を書き換える変換の直し方は、末尾を消して打ち直す形で届く | winit 側に取り込まれたら外す |
| クリップボード | コピー（長押し、「コピー」、選択画面）と貼り付け（入力欄の長押し）は JNI で `ClipboardManager`。外付けキーボードの Ctrl+C / Ctrl+V は window_clipboard が Android 未対応のため使えない | 同じ JNI を iced の Clipboard につなぐ |
| システムフォント | fontdb が見つけないので、`/system/fonts` から CJK・等幅・記号・絵文字を名指しで読む | 端末ごとの差は要確認 |
| 画面の余白（insets） | GameActivity はシステムバーとキーボードの下にも描くので、`HermesActivity` が `onApplyWindowInsets` の値を渡し、それを余白にする | 同左 |
| 一時停止と再開 | iced_winit 0.14.1 が Surface の作り直しに対応していないので、[`vendor/iced_winit`](../vendor/iced_winit/PATCH.md) にパッチを当てて使う | iced 側に取り込まれたら外す |
| 描画 | ソフトウェア（tiny-skia）。AQUOS sense6 の全画面スクロールで約 37 fps | `--features wgpu`（Vulkan/GLES）は未検証 |

`vendor/iced_winit` と `vendor/winit` のパッチは Android 向けのコードの中だけで、PC 版のビルドには影響しません。
