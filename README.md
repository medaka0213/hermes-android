# Hermes Android

[![Android CI](https://github.com/medaka0213/hermes-android/actions/workflows/android.yml/badge.svg?branch=main)](https://github.com/medaka0213/hermes-android/actions/workflows/android.yml) · [APK を入手](https://github.com/medaka0213/hermes-android/releases) · [実機の画面と試験記録](docs/aquos-trial.md) · [常用版の要件](docs/requirements.md)

[Hermes Agent](https://github.com/NousResearch/hermes-agent) の非公式 Android クライアントです。Android 9 以上に対応しています。**0.3.0-trial のチャットは Android の画面で動作します。** Webapp と同じサーバーに接続しますが、Chrome、Custom Tabs、WebView、PC 側の中継、USB は使いません。

## スマホで始める

1. [Releases](https://github.com/medaka0213/hermes-android/releases) のバージョンを確認してください。`v0.2.0-trial` はブラウザで開く旧版です。ネイティブ版には `v0.3.0-trial` 以降の APK が必要です。配布前にソースから試す場合は下の「ビルドとテスト」を参照してください。
2. **サーバーの URL** に Webapp の URL（例：`https://hermes.example.com`）を貼り付けて **ログインへ進む** を押します。ホスト名だけでも HTTPS になります。以前のバージョンで URL を保存済みなら **チャットを開く** を押します。
3. アプリのログイン画面で接続先を確認し、Webapp のユーザー名とパスワードを入力します。ブラウザのログイン状態は引き継ぎません。モデルの API キーや一時ログインリンクは入力しないでください。
4. **会話一覧** から PC の会話を選ぶか、**＋ 新しい会話** をタップします。改行は改行のまま、**送信** を押すと送信します。追加質問には **回答** で返信できます。操作の承認は PC 側で行ってください。
5. アシスタントの返信に `MEDIA:` のローカル画像が含まれる場合は **画像を開く** を押し、ピンチまたはダブルタップで拡大できます。接続中のサーバーが `/api/media` で許可する画像が対象です（PNG・JPEG・GIF・WebP、応答サイズ上限 8 MB）。外部リンクは自動取得しません。

![初回設定、URL の確認方法、保存した接続先。Robolectric で描画した例](docs/evidence/onboarding.png)

## 接続の条件

- PC のアドレスバーの `https://` からホスト名とポート番号までを使います。サーバーでは `hermes config get webapp.public_url` でも確認できます。**接続先を変更** から URL の変更・削除ができます。
- [公式の設定手順](https://hermesagent.com/docs/user-guide/features/webapp-auth) に従って、信頼できる LAN / VPN 内で HTTPS とパスワード認証（`basic`）を使ってください。パスワード認証だけの Webapp を直接インターネットに公開しないでください。SSO 専用、トークン専用、認証プロキシによる別サイトへの転送には未対応です。
- `hermes-gateway-v1` 対応の Gateway が必要です。接続できない場合は VPN、証明書、リバースプロキシの WebSocket 対応を確認します。アプリは `/api/auth/providers`、`/auth/password-login`、`/api/webapp/socket-ticket`、`/api/ws` を同じ接続先で使います。API 互換性は Hermes のバージョンに依存します。
- 一覧には実行環境に残っている会話と保存済みの会話をそれぞれ最大 200 件表示します。切断されたら **再接続** で会話を再取得してください。未確認の送信は自動で再送しません。先に履歴を確認してください。
- アプリが端末に保存するのは接続先 URL だけです。ログイン状態はチャット画面が開いている間のメモリ内に限り、ログアウトすると端末内のセッションを破棄します。サーバーの会話や PC のログインには影響しません。試験用の配布 APK は **デバッグ可能** です。機密情報を含むアカウントや、信頼できないデバッグ環境での使用は避けてください。
- 通常接続での Android 通知はまだありません。下記の ADB 試験は別の機能です。

## 開発者向け：ADB で通知・画像を試す

以下は Webapp 接続とは別の試験です。通常のセットアップには不要です。

![完了通知から開いた会話。テキストの返信と画像のプレビュー](docs/evidence/aquos/02-result.png)

### 試せること

- ほかのアプリを表示中に、追加質問や完了を Android の通知欄で確認する。
- 通知から試験会話を開き、質問への回答や通常のテキストを送る。
- AI の返信が参照した指定 PNG を表示する。タップで全画面、ダブルタップで拡大。

対象は試験セッション 1 件と、起動時に指定した PNG 1 枚だけです。通知は接続中のアプリが端末上で発行します。検証画面は横向きに固定されています。

### ADB 試験の準備

**Android 9 以上**のテスト端末と、ADB・OpenSSL・Python 3.14・Hermes CLI が使える Linux PC を用意します。PC 上で本人のローカル Hermes Gateway を起動し、`hermes gateway attach` が使える環境で実行してください。検証時の Gateway は 1.0.0 です。接続情報や認証情報は共有しないでください。

1. [Releases](https://github.com/medaka0213/hermes-android/releases) から同じバージョンの **APK** と **SHA256SUMS** をダウンロードします。次の例は `v0.2.0-trial` 用です。ダウンロード先でチェックサムが一致することを確認してインストールします。自分で管理し、ADB の接続を許可した端末だけを指定してください。

   ```sh
   sha256sum -c SHA256SUMS
   adb devices
   export TRIAL_DEVICE='対象端末のシリアルに置換'
   adb -s "$TRIAL_DEVICE" install -r hermes-android-0.2.0-trial.apk
   ```

2. 同じシェルで PC に同じタグの中継プログラムを用意します。

   ```sh
   git clone --branch v0.2.0-trial --depth 1 https://github.com/medaka0213/hermes-android.git
   cd hermes-android
   python3.14 -m venv .venv
   .venv/bin/python -m pip install -r tools/requirements.txt
   .venv/bin/python -u tools/companion.py --serial "$TRIAL_DEVICE" --image tools/fixtures/aquos.png
   ```

3. PC に `Trial ready` が出たら、端末で **Hermes Android** を開き、**開発者向け：ADB 接続テスト** をタップします。表示されていなければ URL のヘルプを開きます。通知を許可して「接続済み」を確認し、ほかのアプリに切り替えます。PC の中継コンソールで `ask` を一度入力してください。通知から質問に `Mint` などと答え、完了通知から PNG を確認します。`image` は質問なしの画像表示試験です。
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
