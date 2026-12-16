# Hermes Lite（Android 上の Rust 版・試作）

Rust 版クライアント（[`desktop/`](../README.md)）の画面を、そのまま Android アプリとして動かす試作です（[#29](https://github.com/medaka0213/hermes-android/issues/29)）。
UI は PC 版と同じ iced のコード（`hermes-desktop`）で、この crate は NativeActivity の入口（`android_main`）と、Android でしか要らない設定（フォント、画面の余白、引数の読み方）だけを持ちます。

- パッケージ名は `io.github.medaka0213.hermes.lite`。Java 版（`io.github.medaka0213.hermes.trial`）と並べて入れられます
- 読み取り専用です（会話一覧と履歴の表示）。送信・承認・通知はありません。Java 版との差は [docs/rust-migration.md](../../docs/rust-migration.md) にまとめています
- 対応 ABI は arm64-v8a のみです

## ビルド

必要なもの: Rust 1.88 以降、`rustup target add aarch64-linux-android`、[cargo-ndk](https://github.com/bbqsrc/cargo-ndk)、Android NDK（`ANDROID_NDK_HOME`、または `$ANDROID_HOME/ndk` の最新）、Android SDK（platform 35、build-tools 35）、Java 17 以降。

```sh
desktop/android/build-apk.sh     # ライブラリを cargo-ndk で、APK を Gradle で作り、APK のパスを出す
adb install -r desktop/android/apk/build/outputs/apk/debug/HermesLite-debug.apk
```

`build-apk.sh` は `cargo ndk -t arm64-v8a --platform 28 build --release -p hermes-android` で `libhermes_android.so` を `apk/src/main/jniLibs/` に置き、リポジトリの Gradle Wrapper で `desktop/android/apk` だけを組み立てます（Java 版のビルドと CI には触りません）。

## 起動と引数

引数がなければサインイン画面から始まります。PC 版のコマンドラインと同じ引数を、アプリの領域の `files/args` に 1 行 1 つで書いておくと、その設定で起動します。相対パスは `files/` から読みます。

```sh
# 同じ PC の Gateway（webapp.host: 127.0.0.1）にトークンでつなぐ例。トークンは画面にもログにも出さない
adb reverse tcp:9120 tcp:9120
adb shell "run-as io.github.medaka0213.hermes.lite sh -c 'mkdir -p files && cat > files/session-token'" < "$HERMES_HOME/webapp/session-token"
printf '%s\n' --url http://127.0.0.1:9120 --token-file session-token |
  adb shell "run-as io.github.medaka0213.hermes.lite sh -c 'cat > files/args'"
adb shell am start -n io.github.medaka0213.hermes.lite/android.app.NativeActivity
```

`--bench` などの計測用の出力と、起動・会話を開いたときの時間は logcat のタグ `hermes` に出ます（`adb logcat -s hermes`）。使い終わったら `run-as ... rm -f files/args files/session-token` で消してください。

## 画面と操作

- 幅が 640 dp より狭い（縦持ち）ときは一覧と会話を 1 画面ずつ出し、会話の左上「‹ 一覧」か戻るキーで一覧へ戻ります。一覧では前のスクロール位置と選択が残ります。一覧で戻るとアプリを閉じます
- 横持ちなど 640 dp 以上では PC 版と同じ 2 ペインです。回転しても開いている会話は変わりません。読んでいる位置は下端からの距離で戻すため、折り返しが変わる分だけ見えている行がずれることがあります
- 指で 1:1 にスクロールし、はじくと慣性で流れて減速します。タップは指が 10 dp 以上動いたら取り消します
- コードブロックや表の上で縦に動かしても会話がスクロールします（横に動かしたときだけ、その中が横へ動きます）
- ステータスバー・ナビゲーションバー・キーボードに隠れる分は余白にします

## Android で足りないもの（winit 0.30 / iced 0.14 の制約）

| 項目 | 状態 | 対処の候補 |
| --- | --- | --- |
| ソフトウェアキーボードからの文字入力（日本語を含む） | **できない**。NativeActivity に InputConnection がなく、IME を開いても文字が届かない。ハードウェアキーの入力だけ届く | GameActivity + GameTextInput に替え、winit に IME イベントを渡すパッチを当てる |
| クリップボード（長押しコピー） | できない（window_clipboard が Android 未対応） | JNI で `ClipboardManager` を呼ぶ |
| 通知・バックグラウンド受信 | ない | Java/Kotlin の小さなサービスと JNI |
| アクセシビリティ（TalkBack） | ない（iced に支援技術向けの木がない） | iced の accesskit 対応を待つ |
| システムフォント | fontdb が見つけないので、`/system/fonts` から CJK・等幅・記号・絵文字を名指しで読む | 端末ごとの差は要確認 |
| 画面の余白（insets） | winit が ContentRectChanged を無視するので、`content_rect()` を自分で読む | 同左 |
| 一時停止と再開 | iced_winit 0.14.1 が Surface の作り直しに対応していないので、[`vendor/iced_winit`](../vendor/iced_winit/PATCH.md) にパッチを当てて使う | iced 側に取り込まれたら外す |
| 描画 | ソフトウェア（tiny-skia）。AQUOS sense6 の全画面スクロールで約 37 fps | `--features wgpu`（Vulkan/GLES）は未検証 |

`vendor/iced_winit` のパッチは `cfg(target_os = "android")` の中だけで、PC 版のビルドには影響しません。
