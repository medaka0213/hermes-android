# Hermes Desktop Lite Windows / Linux 実機確認（2026-12-20、win-east02）

[#23](https://github.com/medaka0213/hermes-android/issues/23) の検証として、`v0.8.0-trial` のリリースビルド（Windows x86_64 / Linux x86_64）を `win-east02` 上で確認した。Linux は同じ `win-east02` の WSL2 Ubuntu 26.04 で、Xvfb の X11 を使っている（Wayland の制約は「制約と改善案」を参照）。

## 環境とデータ

| 項目 | Windows | Linux |
| --- | --- | --- |
| 機械 | win-east02（Windows 11 Pro 10.0.26200.10251） | 同じ win-east02 の WSL2 Ubuntu 26.04 LTS |
| CPU | 6 論理 CPU | 4 論理 CPU（WSL2 の `nproc`） |
| 表示 | 通常の Windows デスクトップ | Xvfb `:99`（1600x1000x24、X11）、ソフトウェア描画（tiny-skia） |
| ビルド | `hermes-desktop-0.8.0-trial-windows-x86_64.zip` の `hermes-desktop.exe`（8,322,048 バイト） | `hermes-desktop-0.8.0-trial-linux-x86_64.tar.gz` の `hermes-desktop`（11,786,544 バイト） |

- Gateway は同じ WSL2 内で `hermes gateway run --listen 127.0.0.1:9321`（Hermes Agent v2026.9.24、git `89d051ce`、`HERMES_HOME=/tmp/bench-home`）。Windows のクライアントは WSL2 の localhost 転送経由、Linux のクライアントは同じネットワーク名前空間から接続した。
- 会話は `desktop/bench/synth_sessions.py` の合成データを `POST /api/sessions/import` で投入した 20 件。内訳は `bench_long_301`（301 メッセージ、ツール呼び出し 166 回、本文 28,349 バイト、ツール出力 611,371 バイト）、`bench_short_10`（10 メッセージ、ツール 0 回、4,484 バイト）、`bench_filler_00`〜`17`（各 4 メッセージ）である。
- クライアントは 1 プロセスで、子プロセスは作らない。計測は `--bench` の 1 回を「会話を選択してから、その会話の最初の本文が載ったフレームを描くまで」として行った。

## 会話切替の時間

各条件 42 回、長い会話と短い会話を交互に開いた（`--bench 42 --bench-sessions bench_long_301,bench_short_10`）。各会話 21 回ずつで、キャッシュありでは各会話の 1 回目だけが取得を伴う miss、残り 20 回が hit である。値は ms、p95 は小さい側から数えた順位（nearest-rank）。

| プラットフォーム | キャッシュ | 会話 | n | 中央値 | p95 | 最大 | 失敗 |
| --- | --- | --- | ---: | ---: | ---: | ---: | ---: |
| Windows | なし | 長い会話 | 21 | 106.1 | 149.3 | 192.2 | 0 |
| Windows | なし | 短い会話 | 21 | 82.1 | 193.6 | 229.8 | 0 |
| Windows | あり | 長い会話 | 20 hit（別に miss 1 回 128.4） | 33.9 | 37.4 | 48.3 | 0 |
| Windows | あり | 短い会話 | 20 hit（別に miss 1 回 80.9） | 36.7 | 38.6 | 39.4 | 0 |
| Linux | なし | 長い会話 | 21 | 120.3 | 152.2 | 157.7 | 0 |
| Linux | なし | 短い会話 | 21 | 83.9 | 95.7 | 123.7 | 0 |
| Linux | あり | 長い会話 | 20 hit（別に miss 1 回 74.6） | 27.1 | 31.4 | 31.8 | 0 |
| Linux | あり | 短い会話 | 20 hit（別に miss 1 回 99.1） | 29.0 | 31.9 | 38.8 | 0 |

既存 Desktop（Chromium、同じ PC の Windows 11、2026-12-16 に README に記録した値）は、長い会話で中央値 250〜257 ms・最大 273〜619 ms、短い会話で中央値 268〜272 ms・最大 295〜327 ms だった。既存 Desktop の値は今回の実行では再測定していない。このクライアントのキャッシュあり p95 は Windows 37.4 ms（長い）/ 38.6 ms（短い）、Linux 31.4 ms / 31.9 ms で、目標の 300 ms 以内である。キャッシュなしの p95 は Windows 149.3 ms / 193.6 ms、Linux 152.2 ms / 95.7 ms だった。

## 起動

`--bench` の出力の `connected socket_ms` と `startup list_drawn_ms`（接続して会話一覧を描くまで）を、各リリースビルドの実行で記録した。

| プラットフォーム | 接続 | 一覧描画まで | 条件 |
| --- | ---: | ---: | --- |
| Windows | 82.0 ms | 138.9 ms | キャッシュありの実行（42 回） |
| Windows | 1007.6 ms | 1065.1 ms | キャッシュなしの実行（42 回、この回だけ接続待ち） |
| Windows | 67.4〜117.9 ms | 135.3〜181.3 ms | そのほかの実行（20〜40 回、複数回） |
| Linux | 48.1 ms | 85.5 ms | キャッシュなしの実行（42 回） |
| Linux | 117.6 ms | 152.2 ms | キャッシュありの実行（42 回） |
| Linux | 38.5〜43.2 ms | 75.7〜81.3 ms | そのほかの実行（複数回） |

目標の「通常起動から操作可能になるまで 3 秒以内」に対して、一覧描画までは通常 135〜181 ms（Windows）と 76〜152 ms（Linux）である。1 回だけ 1,065 ms（Windows、接続待ち）を記録したが、3 秒以内である。ログイン画面を経由する初回セットアップは含まない。

## メモリ・CPU・I/O・利用可能 RAM

### 指標

- **Windows:** プライベートワーキングセットは `Win32_PerfFormattedData_PerfProc_Process.WorkingSetPrivate`、ワーキングセットは `Get-Process` の `WorkingSet64`、プライベートバイトは `PrivateMemorySize64`。CPU は `Get-Process` の `CPU`（プロセッサ秒）の差分から求めた 1 コアあたりの割合で、マシン全体の割合はそれを 6 論理 CPU で割った値。I/O は `Win32_Process` の `ReadTransferCount` / `WriteTransferCount` と `Win32_PerfRawData_PerfProc_Process` の `IOReadBytesPersec` / `IOWriteBytesPersec` を記録した（ループバックの WebSocket 通信は含まれない。下の制約を参照）。
- **Linux:** プライベートは `/proc/<pid>/smaps_rollup` の `Private_Clean + Private_Dirty`、RSS は `VmRSS`。CPU は `/proc/<pid>/stat` の `utime + stime` の差分から求めた 1 コアあたりの割合で、マシン全体の割合はそれを 4 論理 CPU で割った値。I/O は `/proc/<pid>/io` の `rchar` / `wchar`（`read(2)` / `write(2)` 系の読み書きバイト数。`recv(2)` / `send(2)` によるソケット通信は含まない）。利用可能 RAM は `MemAvailable`。
- アイドルは、会話一覧を表示したクライアントを 5 秒落ち着かせてから、約 60 秒（Windows は CIM 問い合わせの分だけ長く、127.3 秒）観測した。プロファイルは、キャッシュありで長い会話を開き、15 秒安定させてからホイールを 30 回（上方向）送ってスクロールし、そのあと短い会話へ切り替える `--bench 2 --bench-sessions bench_long_301,bench_short_10 --bench-cache on --bench-interval-ms 24000` を 1 秒間隔で観測した。Windows は `SetCursorPos` と `mouse_event(MOUSEEVENTF_WHEEL)`、Linux は `xdotool` の XTEST 入力を使った。スクロール前後で画面が変わったことは、Windows はスクリーンショットのアプリ領域 197,889 ピクセル（21.8%）の変化と「手順 30」→「手順 26」・「↓ 最新へ」の表示、Linux は 211,964 ピクセル（1600x1000 の 13.2%）の変化で確認した。

### アイドル（表示安定後）

| プラットフォーム | プライベート | ワーキングセット / RSS | CPU（1 コアあたり） | CPU（マシン全体） |
| --- | --- | --- | ---: | ---: |
| Windows（6 論理 CPU） | 中央値 7.91 MiB / 最大 7.96 MiB | 中央値 25.43 MiB / 最大 25.48 MiB | 0.0491% | 0.0082% |
| Linux（4 論理 CPU） | 20.54 MiB（終了時 20.56 MiB） | RSS 26.62 MiB | 0.1500% | 0.0375% |

Windows のプライベートバイト（`PrivateMemorySize64`）は中央値 8.75 MiB だった。どちらもアイドル CPU の目標「マシン全体を 100% として平均 0.1% 以下」を満たす。

### 1 秒ごとのプロファイル（長い会話の安定後 15 秒、スクロール、短い会話へ）

ピークと定常値を分けるため、段階ごとに集計した。Windows のスクロールは 1 秒サンプルにまとまって入ったため、スクロール中の CPU は 1 サンプルの最大値である。Windows の長い会話の読み込みは 1 秒未満で終わるため、1 秒間隔では読み込み中のサンプルが取れないことがあり、読み込みの値は 15 秒間隔で測った回（9.20 MiB）も併記している。

| 段階 | Windows プライベート（Working Set - Private） | Windows CPU 最大（1 コア） | Linux プライベート | Linux RSS 最大 | Linux CPU 最大（1 コア） |
| --- | --- | ---: | --- | --- | ---: |
| 切替前（起動・一覧） | 7.99〜9.21 MiB | 0% | 0.28 MiB（最初のサンプル） | 0.50 MiB | 0% |
| 長い会話の読み込み | 9.20〜9.21 MiB | 3.10% | 21.25 MiB | 27.17 MiB | 19.99% |
| 安定後（スクロール前 15 秒） | 9.21 MiB | 1.55% | 21.25 MiB | 27.17 MiB | 1.00% |
| スクロール中 | 9.21 MiB | 92.47%（1 サンプル） | 最大 24.54 MiB | 30.54 MiB | 80.29% |
| スクロール後（短い会話へ切り替える前） | 10.22 MiB | 0% | 24.54 MiB | 30.54 MiB | 1.00% |
| 短い会話の読み込み | 10.35 MiB | 4.64% | 24.60 MiB | 30.54 MiB | 5.00% |
| 短い会話の安定後 | 10.35 MiB | 0% | 24.64 MiB | 30.67 MiB | 1.00% |

- 長い会話の安定後の定常値は、Windows がプライベート 9.21 MiB・ワーキングセット 27.30 MiB、Linux がプライベート 21.25 MiB・RSS 27.17 MiB。スクロールで古いページを読み込んだ後は Windows 10.22 MiB / Linux 24.54 MiB まで増え、その後は横ばいだった。プロファイル中の最大は Windows 10.35 MiB、Linux 24.64 MiB（RSS 30.67 MiB）である。
- 安定後の CPU は中央値 0% で、10 秒ごとの一覧更新などのときに 1 サンプルだけ 1〜2% になった。スクロール中の 80〜92%（1 コア）は、ソフトウェア描画で古いメッセージを描き出す一時的なピークで、アイドル目標の対象外である。スクロール後に 0% に戻ることを確認した。
- Linux のプロセス I/O（rchar / wchar、`read(2)` / `write(2)` 系の読み書きバイト数で、WebSocket の `recv(2)` / `send(2)` は含まない）は、長い会話の読み込み区間で 741,098 / 5,544 バイト（起動時のフォント・ライブラリの読み込みを含む）、安定後の 15 サンプルで 141,602 / 1,756 バイト、スクロール中の 4 サンプルで 53,110 / 3,384 バイト、スクロール後の 4 サンプルで 47,214 / 580 バイト、短い会話の読み込みで 640 / 835 バイト、短い会話の安定後の 23 サンプルで 236,046 / 2,984 バイトだった。安定後の読み取りは 10 秒ごとの一覧更新などによるファイル読み込みで、アイドル時のディスク読み書きはほぼ 0 である。
- 利用可能 RAM の最小値は、Windows が 25,295,964 kB（約 24.1 GiB）、Linux が 21,193,688 kB（約 20.2 GiB）だった。計測中にメモリ不足は起きていない。
- Windows のプロセス I/O カウンター（`Win32_Process` と `Win32_PerfRawData_PerfProc_Process`）は、切り替え中も数百〜数千バイト程度で、ループバックの WebSocket 通信を捉えていなかった。また、短い会話の安定後の区間でカウンターのリセットによる負の差分が出た。Windows の I/O はファイル・デバイス I/O の記録として扱い、ネットワーク転送量はこの計測では取れていない。

## 目標の達成状況

| 目標 | 目標値 | Windows | Linux | 判定 |
| --- | --- | --- | --- | --- |
| 長い会話の表示安定後のメモリ | アプリ全プロセスのプライベートワーキングセット合計 200 MiB 以下（Windows） | 定常 9.21 MiB / プロファイル最大 10.35 MiB（1 プロセス） | 参考: プライベート定常 21.25 MiB / 最大 24.64 MiB、RSS 最大 30.67 MiB | 達成 |
| キャッシュ済みの会話切替から最初の本文描画 | p95 300 ms 以内 | 37.4 ms（長い会話）/ 38.6 ms（短い会話） | 31.4 ms / 31.9 ms | 達成 |
| 通常起動から操作可能になるまで | 3 秒以内 | 135〜181 ms（通常、一覧描画まで・接続込み。1 回 1,065 ms） | 76〜152 ms（同左） | 達成 |
| 同期完了後のアイドル CPU | マシン全体 100% で平均 0.1% 以下 | 0.0082%（1 コア 0.0491%、6 CPU） | 0.0375%（1 コア 0.1500%、4 CPU） | 達成 |

目標未達の項目はなかった。既存 Desktop の比較値は README の 2026-12-16 の表（同じ PC の Windows 11）を参照した。

## 制約と改善案

- **Linux の確認環境:** この確認は WSL2 Ubuntu 26.04 上の X11（Xvfb）で行った。WSLg の Wayland（`WAYLAND_DISPLAY=wayland-0`）では、この環境でウィンドウが作られず `Io error: Broken pipe` / `Connection reset by peer` で終了したため、`WAYLAND_DISPLAY` を外して X11 に切り替えた。bare-metal の Linux デスクトップ（X11 / Wayland）と GPU 描画は未確認である。実機の Linux デスクトップで Wayland の動作を確認し、必要なら WSLg / winit の Wayland 経路を調べて改善する。
- **ネットワーク I/O:** Windows のプロセス I/O カウンターと Linux の `rchar` / `wchar` は、どちらもループバック WebSocket の `recv(2)` / `send(2)` による送受信を含まない。ネットワーク転送量を含めるには、Gateway 側のバイト数か ETW / ネットワーク カウンターで測る必要がある。今回のメモリ・CPU・RAM の結論には影響しない。
- **既存 Desktop の比較:** 既存 Desktop の値は 2026-12-16 に記録済みのものを参照した。今回のクライアントの値は WSL2 経由の Gateway に対して測っているため、ネイティブの Gateway に対して測った既存の 9.9 ms の表とは条件が違う。比較は同じ合成データ・同じ PC で行った既存値と、キャッシュあり p95 37.4 ms（Windows）/ 31.4 ms（Linux）で行っている。
- **スクロール中の CPU:** 古いメッセージを X11 のソフトウェア描画で描き出すときに 1 秒サンプルで 80〜92%（1 コア）まで上がった。アイドル目標は満たしているが、スクロール中の CPU をさらに下げるなら、描画のバッチ化や GPU 機能（`--features wgpu`）の利用を検討する。
