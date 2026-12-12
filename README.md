# Hermes Android

[![Android CI](https://github.com/medaka0213/hermes-android/actions/workflows/android.yml/badge.svg?branch=main)](https://github.com/medaka0213/hermes-android/actions/workflows/android.yml) · [APK を入手](https://github.com/medaka0213/hermes-android/releases) · [実機の画面と試験記録](docs/aquos-trial.md) · [常用版の要件](docs/requirements.md)

[Hermes Agent](https://github.com/NousResearch/hermes-agent) の非公式 Android クライアント。PC で始めた試験会話の追加質問に通知から回答し、完了後に返信の画像を拡大して確認できます。

> **ADB を使う検証版です。** APK を入れるだけでは接続できません。PC 上の Hermes Gateway とこのリポジトリの `tools/companion.py` が必要です。アプリ終了中のプッシュ通知、過去の会話一覧、承認操作にはまだ対応していません。

![完了通知から開いた会話。テキストの返信と画像のプレビュー](docs/evidence/aquos/02-result.png)

## 試せること

- ほかのアプリを表示中に、追加質問や完了を Android の通知欄で確認する。
- 通知から試験会話を開き、質問への回答や通常のテキストを送る。
- AI の返信が参照した指定 PNG を表示する。タップで全画面、ダブルタップで拡大。

対象は試験セッション 1 件と、起動時に指定した PNG 1 枚だけです。通知は接続中のアプリが端末上で発行します。検証画面は横向きに固定されています。

## セットアップ

**Android 9 以上**のテスト端末と、ADB・OpenSSL・Python 3.14・Hermes CLI が使える Linux PC を用意します。PC 上で本人のローカル Hermes Gateway を起動し、`hermes gateway attach` が使える環境で実行してください。検証時の Gateway は 1.0.0 です。接続情報や認証情報は共有しないでください。

1. [Releases](https://github.com/medaka0213/hermes-android/releases) から同じバージョンの **APK** と **SHA256SUMS** をダウンロードします。次の例は `v0.1.0-trial` 用です。ダウンロード先でチェックサムが一致することを確認してインストールします。自分で管理し、ADB の接続を許可した端末だけを指定してください。

   ```sh
   sha256sum -c SHA256SUMS
   adb devices
   export TRIAL_DEVICE='対象端末のシリアルに置換'
   adb -s "$TRIAL_DEVICE" install hermes-android-0.1.0-trial.apk
   ```

2. 同じシェルで PC に同じタグの中継プログラムを用意します。

   ```sh
   git clone --branch v0.1.0-trial --depth 1 https://github.com/medaka0213/hermes-android.git
   cd hermes-android
   python3.14 -m venv .venv
   .venv/bin/python -m pip install -r tools/requirements.txt
   .venv/bin/python -u tools/companion.py --serial "$TRIAL_DEVICE" --image tools/fixtures/aquos.png
   ```

3. PC に `Trial ready` が出たら、端末で **Hermes Trial** を開きます。通知を許可して「接続済み」を確認し、ほかのアプリに切り替えます。PC の中継コンソールで `ask` を一度入力してください。通知から質問に `Mint` などと答え、完了通知から PNG を確認します。`image` は質問なしの画像表示試験です。
4. 終了時は中継コンソールで `quit` を入力し、`Trial closed` と終了を確認します。転送と一時ペアリングは終了時に解除します。試験版が不要なら `adb -s "$TRIAL_DEVICE" uninstall io.github.medaka0213.hermes.trial` で削除できます。

`ask` と `image` は実際のモデルに送信され、利用料金が発生する場合があります。試験のプロンプトには指定ファイルの絶対パスを含みます。個人情報を含まない場所にある付属のテスト画像を使い、普段の会話や機密情報は入力しないでください。ペアリングのために `adb run-as` を使うので、配布版も **デバッグ可能な APK** です。中継は常駐サービスではありません。タイムアウト後も `Trial closed` のまま終了しなければ、Enter を押して終了を確認してください。

## ビルドとテスト

JDK 17、Android SDK Platform 35 と Build Tools 35.0.0 を使います。Python の依存関係は上の手順で準備します。

```sh
.venv/bin/python -m unittest discover -s tools -v
./gradlew :app:testDebugUnitTest :app:lintDebug :app:assembleDebug
```

成果物は `app/build/outputs/apk/debug/app-debug.apk` です。端末を指定しない場合は実機テストをスキップします。実機の接続・横向き・送信欄を読み取り専用で確認するには、検証アプリが接続済みで前面にある状態で `TRIAL_DEVICE` を設定し、`EXPECT_TRIAL=1 .venv/bin/python -m unittest discover -s tools -v` を実行します。別アプリとの共存確認には `TRIAL_FOREGROUND_APP` にそのパッケージ名を指定できます。

## 配布

[GitHub Actions](.github/workflows/android.yml) で `main` への push・Pull Request・手動実行・`v*` タグを検証します。Python テスト、Android 単体テスト、Lint が通ったあとに APK をビルドして検査し、Actions のデバッグ成果物を 14 日間保存します。CI では端末を操作しません。

`versionName` に対応する `vX.Y.Z-trial` または `vX.Y.Z-trial.N` タグを push すると、検査済み APK に配布専用の署名を付け、APK と `SHA256SUMS` を GitHub Releases にプレリリースとして掲載します。**インストールには Releases 版を推奨します。** ローカルビルドや Actions のデバッグ成果物は署名が異なるため、配布版に上書きできません。

配布証明書の SHA-256（`apksigner verify --print-certs` で確認）:

```text
1007eb2a288317257e06cc7e2ce5e7407a188a0676e979c44676b0fc33c1d791
```

メンテナー向け：次回は `app/build.gradle` の `versionCode` と `versionName` を更新し、`main` の CI 成功後、対応するタグを作成します。署名は `v*` タグだけに限定した `trial-release` 環境の `TRIAL_KEYSTORE_B64`（専用 PKCS#12、alias `trial`）と `TRIAL_KEYSTORE_PASSWORD` を使用します。署名ジョブはプロジェクトをチェックアウトせず、証明書の指紋が一致しない場合は配布しません。
