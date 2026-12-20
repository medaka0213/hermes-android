#!/usr/bin/env bash
# 実機 QA 用の一時 Hermes Webapp を立てる・確かめる・片付ける。
#
# 本番の Gateway とは別の HOME / HERMES_HOME で動かす。hermes には env -i で必要な
# 環境変数だけを渡すので、この shell の認証情報（トークン等）は引き継がない。
# 端末からは `adb reverse` で http://127.0.0.1:PORT に接続する（HTTP は 127.0.0.1 だけ許される）。
# adb reverse の PC 側は loopback に届く。Gateway は特定アドレス（Tailscale 等）で待ち受けると、同じポートの
# 127.0.0.1 にも（同じサインインのもとで）待ち受ける（loopback companion）ので、中継は要らない。
# up / status は、その 127.0.0.1:PORT が待ち受けていてサインインできることを確かめる。
#
#   qa-webapp.sh up       起動。初回は使い捨てパスワードを作り、ログインを確かめる
#   qa-webapp.sh status   待ち受け・gateway の状態・端末の reverse を表示する
#   qa-webapp.sh down     gateway を止め、reverse とこの QA 環境（パスワード含む）を消す
#
# 環境変数:
#   HERMES_QA_DIR   状態の置き場（既定 $HOME/.cache/hermes-android-qa）
#   HERMES_QA_HOST  up のときの待ち受けアドレス（既定 `tailscale ip -4` の先頭）。
#                   127.0.0.1 だけだとパスワードでのサインインが 403 になる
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
PW_TMP="$PW_FILE.new"   # 設定が済むまでのパスワード（済んだら PW_FILE へ移す）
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

# hermes を、認証情報を含まない環境で、この QA の HOME と HERMES_HOME のもとで動かす
run_hermes() {
  env -i PATH="$PATH" LANG="${LANG:-C.UTF-8}" HOME="$QA_HOME" HERMES_HOME="$QA_HERMES_HOME" hermes "$@"
}

# pid file の pid が、この QA の gateway のものかを確かめる（同じ pid の別プロセスには触れない）
qa_pid() {
  [ -f "$PID_FILE" ] || return 0
  local pid
  pid="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["pid"])' "$PID_FILE" 2>/dev/null || true)"
  [ -n "$pid" ] || return 0
  kill -0 "$pid" 2>/dev/null || return 0
  if tr '\0' '\n' <"/proc/$pid/environ" 2>/dev/null | grep -qx "HERMES_HOME=$QA_HERMES_HOME"; then
    echo "$pid"
  fi
}

# 止まるまで待つ。止まらなければ失敗にし、状態は消さない
stop_gateway() {
  local pid
  pid="$(qa_pid)"
  [ -n "$pid" ] || return 0
  kill "$pid" 2>/dev/null || true
  for _ in $(seq 20); do
    kill -0 "$pid" 2>/dev/null || return 0
    sleep 0.5
  done
  die "gateway (pid $pid) が止まりません。状態は消していません（手で確認してください）"
}

# ADDR:PORT で待ち受けているか
listening() {
  ss -H -ltn 2>/dev/null | awk -v want="$1:$PORT" '$4 == want { found = 1 } END { exit !found }'
}

# start_gateway ADDR: 待ち受けアドレスを指定して起動する。ADDR が loopback 以外のときは、端末の reverse が
# 届く 127.0.0.1:PORT（loopback companion）も待ち受けるまで待つ
start_gateway() {
  local addr="$1" want a ok
  want="$addr"
  [ "$addr" = 127.0.0.1 ] || want="$addr 127.0.0.1"
  if ! run_hermes webapp --host "$addr" --port "$PORT" --no-open --skip-build >"$DIR/start.log" 2>&1; then
    tail -n 20 "$DIR/start.log" >&2
    stop_gateway
    die "起動に失敗しました（ログ: $DIR/start.log）"
  fi
  for _ in $(seq 30); do
    ok=1
    for a in $want; do listening "$a" || ok=0; done
    [ "$ok" = 1 ] && return 0
    sleep 1
  done
  for a in $want; do
    listening "$a" || die "${a}:${PORT} で待ち受けしませんでした（ログ: $DIR/start.log）"
  done
}

# login_code HOST: HOST:PORT の password-login が返した HTTP ステータスだけを表示する（つながらなければ 0）。
# パスワードも応答本文も表示しない。パスワードを送るので、proxy の環境変数は引き継がず（env -i）、
# urllib にも proxy を使わせない（ProxyHandler）
login_code() {
  env -i PATH="$PATH" python3 - "$1" "$PORT" "$PW_FILE" "$QA_USER" <<'PY'
import json, sys, urllib.request, urllib.error
host, port, pw_file, user = sys.argv[1], sys.argv[2], sys.argv[3], sys.argv[4]
pw = open(pw_file).read().strip()
req = urllib.request.Request(
    f"http://{host}:{port}/auth/password-login",
    data=json.dumps({"provider": "basic", "username": user, "password": pw}).encode(),
    headers={"content-type": "application/json"})
# 環境変数の proxy を通さず、直接つなぐ
opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
try:
    print(opener.open(req, timeout=10).status)
except urllib.error.HTTPError as e:
    print(e.code)
except Exception:
    print(0)
PY
}

# サインインを確かめる。端末の reverse が使う 127.0.0.1 と、この PC の待ち受けアドレスの両方を見て、200 以外は失敗にする
check_login() {
  local host code
  for host in 127.0.0.1 "$HOST"; do
    code="$(login_code "$host")"
    [ "$code" = "200" ] || die "サインインを確かめられませんでした（$host:$PORT, HTTP $code）"
    echo "password-login ($host): 200"
  done
}

# 初回: パスワードを作って Hermes に設定する。生成と設定が両方済んでから $PW_FILE に移すので、途中で
# 失敗・中断しても「ファイルはあるが未設定」にはならず、次の up でやり直せる
setup_password() {
  # 認証なしでは非 loopback に待ち受けできないので、初回だけ 127.0.0.1 で設定を作ってパスワードを入れる
  (umask 077; python3 -c 'import secrets,string; a=string.ascii_letters+string.digits; print("".join(secrets.choice(a) for _ in range(20)), end="")' >"$PW_TMP")
  if ! ( start_gateway 127.0.0.1 && run_hermes webapp password --username "$QA_USER" --password-stdin <"$PW_TMP" >/dev/null 2>&1 ); then
    stop_gateway
    die "初回のパスワード設定に失敗しました（次の up でやり直します）"
  fi
  stop_gateway
  mv "$PW_TMP" "$PW_FILE"
}

cmd_up() {
  # どこで失敗・中断しても、未設定のパスワードの一時ファイルは残さない
  trap 'rm -f "$PW_TMP"' EXIT
  trap 'exit 130' INT
  trap 'exit 143' TERM
  pick_host
  mkdir -p "$QA_HOME"
  chmod 700 "$DIR" "$QA_HOME"
  stop_gateway
  [ -f "$PW_FILE" ] || setup_password
  start_gateway "$HOST"
  check_login
  $ADB reverse "tcp:$PORT" "tcp:$PORT" >/dev/null || die "adb reverse に失敗しました（端末の接続を確認）"
  echo "adb reverse: tcp:$PORT -> tcp:$PORT"
  cat <<EOF
端末の Hermes Lite（QA 版）で:
  サーバー URL : http://127.0.0.1:$PORT
  ユーザー名   : $QA_USER
  パスワード   : $PW_FILE （0600。中身は表示しない。端末には手で入力する）
EOF
}

cmd_status() {
  local pid
  pid="$(qa_pid)"
  if [ -n "$pid" ]; then echo "gateway: running (pid $pid)"; else echo "gateway: not running"; fi
  ss -ltn 2>/dev/null | grep -E ":${PORT} " || echo "listen: none on :$PORT"
  # 端末の adb reverse は PC の 127.0.0.1:PORT に届く。待ち受けとサインインを確かめる
  if listening 127.0.0.1; then
    echo "device path: 127.0.0.1:$PORT listening"
    if [ -n "$pid" ] && [ -f "$PW_FILE" ]; then
      echo "device path: password-login HTTP $(login_code 127.0.0.1)"
    fi
  else
    echo "device path: 127.0.0.1:$PORT NOT listening (端末から届きません)"
  fi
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
