#!/usr/bin/env bash
# 実機 QA 用の一時 Hermes Webapp を立てる・片付ける。
#
# 本番の Gateway とは別の HOME / HERMES_HOME で動かす。メッセージング用のトークンや
# LLM の OAuth は引き継がないので、この Webapp から外部へ送信する設定はない。
# 端末からは `adb reverse` で http://127.0.0.1:PORT に接続する（HTTP は 127.0.0.1 だけ許可される）。
#
#   qa-webapp.sh up       起動。初回は使い捨てパスワードを作り、ログイン確認まで行う
#   qa-webapp.sh status   待ち受け・gateway の pid・端末の reverse を表示する
#   qa-webapp.sh down     gateway を止め、reverse とこの QA 環境（パスワード含む）を消す
#
# 環境変数:
#   HERMES_QA_DIR   状態の置き場（既定 $HOME/.cache/hermes-android-qa）
#   HERMES_QA_HOST  待ち受けアドレス（既定 `tailscale ip -4` の先頭）。127.0.0.1 だけでは
#                   password-login が 403 になるため、この機の Tailscale アドレスなどを使う
#   HERMES_QA_PORT  ポート（既定 9130）
#   ADB             adb コマンド（既定 adb。複数端末なら ADB="adb -P 5037 -s <serial>"）
#
# パスワードは $HERMES_QA_DIR/password（0600）にだけ置く。標準出力・ログには出さない。
set -euo pipefail

DIR="${HERMES_QA_DIR:-$HOME/.cache/hermes-android-qa}"
QA_HOME="$DIR/home"
QA_HERMES_HOME="$QA_HOME/.hermes"
PORT="${HERMES_QA_PORT:-9130}"
HOST="${HERMES_QA_HOST:-}"
ADB="${ADB:-adb}"
PW_FILE="$DIR/password"
PID_FILE="$QA_HERMES_HOME/gateway.pid"
QA_USER=qa

die() { echo "error: $*" >&2; exit 1; }

pick_host() {
  if [ -z "$HOST" ]; then
    HOST="$(tailscale ip -4 2>/dev/null | head -n 1 || true)"
  fi
  [ -n "$HOST" ] || die "HERMES_QA_HOST を指定してください（tailscale ip -4 が取れませんでした）"
  case "$HOST" in
    127.*|localhost|0.0.0.0|::*) die "HERMES_QA_HOST に loopback や全インターフェースは使えません（個別アドレスを指定）" ;;
  esac
}

# 本番と取り違えないよう、この QA home の pid file に書かれた pid だけを対象にする
qa_pid() {
  [ -f "$PID_FILE" ] || return 0
  python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["pid"])' "$PID_FILE" 2>/dev/null || true
}

run_hermes() {
  HOME="$QA_HOME" HERMES_HOME="$QA_HERMES_HOME" hermes "$@"
}

stop_gateway() {
  local pid
  pid="$(qa_pid)"
  if [ -n "$pid" ] && kill -0 "$pid" 2>/dev/null; then
    kill "$pid"
    for _ in $(seq 20); do kill -0 "$pid" 2>/dev/null || break; sleep 0.5; done
  fi
}

# start_gateway ADDR: 待ち受けアドレスを指定して起動する
start_gateway() {
  local addr="$1"
  if ! run_hermes webapp --host "$addr" --port "$PORT" --no-open --skip-build >"$DIR/start.log" 2>&1; then
    tail -n 20 "$DIR/start.log" >&2
    stop_gateway
    die "起動に失敗しました（ログ: $DIR/start.log）"
  fi
  for _ in $(seq 30); do
    if ss -ltn 2>/dev/null | grep -q "${addr}:${PORT} "; then return 0; fi
    sleep 1
  done
  die "${addr}:${PORT} で待ち受けしませんでした（ログ: $DIR/start.log）"
}

check_login() {
  # 結果のステータスだけを出す（パスワードも応答本文も出さない）
  python3 - "$HOST" "$PORT" "$PW_FILE" "$QA_USER" <<'PY'
import json, sys, urllib.request, urllib.error
host, port, pw_file, user = sys.argv[1], sys.argv[2], sys.argv[3], sys.argv[4]
pw = open(pw_file).read().strip()
req = urllib.request.Request(
    f"http://{host}:{port}/auth/password-login",
    data=json.dumps({"provider": "basic", "username": user, "password": pw}).encode(),
    headers={"content-type": "application/json"})
try:
    print("password-login:", urllib.request.urlopen(req, timeout=10).status)
except urllib.error.HTTPError as e:
    print("password-login:", e.code)
PY
}

cmd_up() {
  pick_host
  mkdir -p "$QA_HOME"
  chmod 700 "$DIR" "$QA_HOME"
  stop_gateway
  if [ ! -f "$PW_FILE" ]; then
    # 認証なしでは非 loopback に待ち受けできないので、初回だけ 127.0.0.1 で設定を作ってパスワードを入れる
    (umask 077; python3 -c 'import secrets,string; a=string.ascii_letters+string.digits; print("".join(secrets.choice(a) for _ in range(20)), end="")' >"$PW_FILE")
    start_gateway 127.0.0.1
    run_hermes webapp password --username "$QA_USER" --password-stdin <"$PW_FILE" >/dev/null 2>&1 \
      || { stop_gateway; die "パスワードを設定できませんでした"; }
    stop_gateway
  fi
  start_gateway "$HOST"
  check_login
  $ADB reverse "tcp:$PORT" "tcp:$PORT" >/dev/null && echo "adb reverse: tcp:$PORT -> tcp:$PORT"
  cat <<EOF
端末の Hermes Lite（QA 版）で:
  サーバー URL : http://127.0.0.1:$PORT
  ユーザー名   : $QA_USER
  パスワード   : $PW_FILE （0600。中身は表示しない。端末には手で入力する）
EOF
}

cmd_status() {
  pick_host
  local pid
  pid="$(qa_pid)"
  if [ -n "$pid" ] && kill -0 "$pid" 2>/dev/null; then echo "gateway: running (pid $pid)"; else echo "gateway: not running"; fi
  ss -ltn 2>/dev/null | grep -E ":${PORT} " || echo "listen: none on :$PORT"
  $ADB reverse --list 2>/dev/null | grep -E "tcp:$PORT" || echo "adb reverse: none"
}

cmd_down() {
  stop_gateway
  $ADB reverse --remove "tcp:$PORT" >/dev/null 2>&1 || true
  rm -rf "$DIR"
  echo "stopped, reverse removed, $DIR removed"
}

case "${1:-}" in
  up) cmd_up ;;
  status) cmd_status ;;
  down) cmd_down ;;
  *) echo "usage: $0 up|status|down" >&2; exit 2 ;;
esac
